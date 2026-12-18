//! vmpire-login: asks the host's login system (PAM) whether a password is
//! right, for the web service. systemd starts one for each question
//! (vmpire-login.socket), with the connection as its standard input and
//! output; it answers and ends. See host.rs.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::Write;
use vmpire::host::{self, Answer, Question};

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

#[repr(C)]
struct Conversation {
    talk: extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int,
    data: *mut c_void,
}

// (linked by build.rs: -l:libpam.so.0)
unsafe extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const Conversation, h: *mut *mut c_void) -> c_int;
    fn pam_set_item(h: *mut c_void, item: c_int, value: *const c_void) -> c_int;
    fn pam_get_item(h: *const c_void, item: c_int, value: *mut *const c_void) -> c_int;
    fn pam_authenticate(h: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(h: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(h: *mut c_void, status: c_int) -> c_int;
    fn pam_strerror(h: *mut c_void, code: c_int) -> *const c_char;
}

// Linux-PAM's numbers (security/_pam_types.h)
const SUCCESS: c_int = 0;
const BUF_ERR: c_int = 5;
const PERM_DENIED: c_int = 6;
const AUTH_ERR: c_int = 7;
const USER_UNKNOWN: c_int = 10;
const MAXTRIES: c_int = 11;
const NEW_AUTHTOK_REQD: c_int = 12;
const ACCT_EXPIRED: c_int = 13;
const CONV_ERR: c_int = 19;
const USER: c_int = 2;
const RHOST: c_int = 4;
const PROMPT_ECHO_OFF: c_int = 1;
const PROMPT_ECHO_ON: c_int = 2;
const SILENT: c_int = 0x8000;
const DISALLOW_NULL_AUTHTOK: c_int = 1;

/// The password, which is given once: a second question is about something
/// else (a code from a telephone, a new password), which VMpire cannot ask.
struct Once(Option<CString>);

extern "C" fn talk(n: c_int, messages: *mut *const Message, out: *mut *mut Response, data: *mut c_void) -> c_int {
    let n = usize::try_from(n).unwrap_or(0);
    if n == 0 || n > 32 {
        return CONV_ERR;
    }
    // SAFETY: PAM passes n pointers to messages, and what pam_start was given
    // as data, which outlives it. PAM frees the answers with free().
    unsafe {
        let once = &mut *data.cast::<Once>();
        let a = libc::calloc(n, size_of::<Response>()).cast::<Response>();
        if a.is_null() {
            return BUF_ERR;
        }
        for i in 0..n {
            let m = &**messages.add(i);
            let password = match m.style {
                PROMPT_ECHO_OFF => once.0.take(),
                PROMPT_ECHO_ON => None,
                // (a remark or an error: nobody to show it to)
                _ => continue,
            };
            let Some(p) = password else {
                for j in 0..i {
                    libc::free((*a.add(j)).text.cast());
                }
                libc::free(a.cast());
                return CONV_ERR;
            };
            (*a.add(i)).text = libc::strdup(p.as_ptr());
        }
        *out = a;
    }
    SUCCESS
}

fn check(service: &str, q: &Question) -> Answer {
    let failed = |t: &str| Answer::Failed(t.into());
    let (Ok(service), Ok(user), Ok(from), Ok(password)) = (CString::new(service), CString::new(q.user.as_str()), CString::new(q.from.as_str()), CString::new(q.password.0.as_str())) else {
        return Answer::Wrong;
    };
    // (an account without a password must not be open to everyone)
    if password.is_empty() || !vmpire::accounts::valid_username(&q.user) || q.user.eq_ignore_ascii_case("root") {
        return Answer::Wrong;
    }
    let mut once = Once(Some(password));
    let conv = Conversation { talk, data: (&raw mut once).cast() };
    let mut h = std::ptr::null_mut();
    // SAFETY: the strings, conv and once live until pam_end, after which h is
    // not used.
    unsafe {
        let r = pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut h);
        if r != SUCCESS || h.is_null() {
            return failed("PAM did not start");
        }
        let why = |r: c_int| {
            let t = pam_strerror(h, r);
            if t.is_null() { r.to_string() } else { CStr::from_ptr(t).to_string_lossy().into_owned() }
        };
        pam_set_item(h, RHOST, from.as_ptr().cast());
        let mut r = pam_authenticate(h, SILENT | DISALLOW_NULL_AUTHTOK);
        let a = if r == SUCCESS {
            r = pam_acct_mgmt(h, SILENT | DISALLOW_NULL_AUTHTOK);
            // (PAM may have settled on another name)
            let mut name: *const c_void = std::ptr::null();
            pam_get_item(h, USER, &mut name);
            let uid = if name.is_null() { None } else { host::uid(&CStr::from_ptr(name.cast()).to_string_lossy()) };
            match (r, uid) {
                (_, Some(0)) => Answer::Refused,
                (SUCCESS, Some(_)) => Answer::Yes,
                (SUCCESS, None) => failed("the host knows no such user"),
                (NEW_AUTHTOK_REQD, _) => Answer::Expired,
                _ => Answer::Refused,
            }
        } else {
            match r {
                AUTH_ERR | USER_UNKNOWN | MAXTRIES | PERM_DENIED => Answer::Wrong,
                NEW_AUTHTOK_REQD => Answer::Expired,
                ACCT_EXPIRED => Answer::Refused,
                r => failed(&why(r)),
            }
        };
        if a != Answer::Yes {
            eprintln!("{} from {}: {a:?} ({})", q.user, q.from, why(r));
        }
        pam_end(h, r);
        a
    }
}

fn answer() -> Answer {
    let r = (|| {
        let who = vmpire::helper::peer_of(0)?;
        if who != 0 && who != vmpire::helper::account(vmpire::service_user::SERVICE_USER)?.0 {
            anyhow::bail!("user {who} may not ask");
        }
        let config = vmpire::config::Config::load(std::path::Path::new(vmpire::DEFAULT_CONFIG))?;
        let Some(service) = config.host_logins else { anyhow::bail!("host logins are turned off") };
        host::check_service(&service)?;
        Ok(check(&service, &Question::read(std::io::stdin())?))
    })();
    r.unwrap_or_else(|e: anyhow::Error| {
        eprintln!("{e:#}");
        Answer::Failed(format!("{e:#}"))
    })
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("vmpire-login {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let a = answer();
    if let Ok(t) = serde_json::to_string(&a) {
        // (the web service may have gone)
        let _ = writeln!(std::io::stdout(), "{t}");
    }
}
