//! Sending a mail through a mail server: plain SMTP, as the server on the
//! host itself or on its own network takes it. It knows no passwords or
//! encryption; a mail server on the host does that for mail going further.

use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct Mail {
    pub from: String,
    pub to: String,
    pub subject: String,
    /// The Date header.
    pub date: String,
    /// The Message-ID, without its brackets.
    pub id: String,
    pub text: String,
    /// (name, contents) of a CSV file to go with it.
    pub csv: Option<(String, String)>,
}

/// A user's name on the host, or an address; nothing that could be taken
/// for more than one, or for a command.
pub fn valid_address(a: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._+-=".contains(c));
    match a.split_once('@') {
        None => ok(a),
        Some((user, host)) => ok(user) && ok(host),
    }
}

fn base64(data: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for (i, c) in data.chunks(3).enumerate() {
        // (lines of 76 characters)
        if i > 0 && i % 19 == 0 {
            out += "\r\n";
        }
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for k in 0..4 {
            out.push(if k <= c.len() { SET[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

impl Mail {
    /// The whole message. Its parts are in base64, so no line is too long
    /// or starts with a dot.
    fn message(&self) -> String {
        let word = format!("=?UTF-8?B?{}?=", base64(self.subject.as_bytes()).replace("\r\n", ""));
        let subject = if self.subject.is_ascii() { self.subject.replace(['\r', '\n'], " ") } else { word };
        let mut m = format!(
            "From: VMpire <{}>\r\nTo: {}\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: <{}>\r\nMIME-Version: 1.0\r\nAuto-Submitted: auto-generated\r\n",
            self.from, self.to, self.date, self.id
        );
        let text = format!("Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n", base64(self.text.as_bytes()));
        match &self.csv {
            None => m += &text,
            Some((name, csv)) => {
                let b = "=_vmpire_report"; // (cannot be in base64)
                m += &format!(
                    "Content-Type: multipart/mixed; boundary=\"{b}\"\r\n\r\n--{b}\r\n{text}--{b}\r\nContent-Type: text/csv; charset=utf-8; name=\"{name}\"\r\n\
                     Content-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--{b}--\r\n",
                    base64(csv.as_bytes())
                );
            }
        }
        m
    }

    /// Hands the mail to the server (HOST:PORT). Blocking.
    pub fn send(&self, server: &str) -> Result<()> {
        if !valid_address(&self.from) || !valid_address(&self.to) {
            bail!("bad mail address");
        }
        let mut last = None;
        let addrs = server.to_socket_addrs().with_context(|| format!("no mail server {server}"))?;
        let stream = addrs.into_iter().find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(15)).map_err(|e| last = Some(e)).ok());
        let Some(stream) = stream else {
            bail!("the mail server {server} does not answer{}", last.map(|e| format!(": {e}")).unwrap_or_default());
        };
        stream.set_read_timeout(Some(WAIT))?;
        stream.set_write_timeout(Some(WAIT))?;
        let mut r = BufReader::new(stream);
        let host = self.from.split_once('@').map_or("localhost", |a| a.1);
        answer(&mut r, "", '2')?;
        answer(&mut r, &format!("EHLO {host}\r\n"), '2')?;
        answer(&mut r, &format!("MAIL FROM:<{}>\r\n", self.from), '2')?;
        answer(&mut r, &format!("RCPT TO:<{}>\r\n", self.to), '2')?;
        answer(&mut r, "DATA\r\n", '3')?;
        answer(&mut r, &format!("{}.\r\n", self.message()), '2')?;
        // (it is sent: how the goodbye goes does not matter)
        let _ = answer(&mut r, "QUIT\r\n", '2');
        Ok(())
    }
}

/// Says something, and reads an answer that should start with `want`.
fn answer(r: &mut BufReader<TcpStream>, say: &str, want: char) -> Result<()> {
    r.get_mut().write_all(say.as_bytes()).context("the mail server hung up")?;
    loop {
        let mut line = Vec::new();
        std::io::Read::take(&mut *r, 4096).read_until(b'\n', &mut line).context("the mail server stopped answering")?;
        let line = String::from_utf8_lossy(&line).trim().to_string();
        if line.is_empty() {
            bail!("the mail server hung up");
        }
        if line.as_bytes().get(3) == Some(&b'-') {
            continue;
        }
        if !line.starts_with(want) {
            bail!("the mail server said: {line}");
        }
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding() {
        assert_eq!((base64(b"M"), base64(b"Ma"), base64(b"Man")), ("TQ==".into(), "TWE=".into(), "TWFu".into()));
        assert!(base64(&[0; 200]).lines().all(|l| l.len() <= 76));
        assert!(valid_address("root") && valid_address("a.b+c@example.org"));
        for bad in ["", "a b", "a@b@c", "a>\r\nDATA", "-x", "a@", "a,b"] {
            assert!(!valid_address(bad), "{bad}");
        }
    }

    /// A mail server that takes one mail, or refuses the receiver.
    fn server(refuse: bool) -> (String, std::thread::JoinHandle<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        let t = std::thread::spawn(move || {
            let mut r = BufReader::new(l.accept().unwrap().0);
            let mut all = String::new();
            let mut data = false;
            r.get_mut().write_all(b"220 hi\r\n").unwrap();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return all;
                }
                all += &line;
                let say = match line.trim() {
                    "." => {
                        data = false;
                        "250 taken"
                    }
                    _ if data => continue,
                    "DATA" => {
                        data = true;
                        "354 go on"
                    }
                    l if l.starts_with("EHLO") => "250-me\r\n250 SIZE",
                    l if refuse && l.starts_with("RCPT") => "550 no such user",
                    _ => "250 ok",
                };
                r.get_mut().write_all(format!("{say}\r\n").as_bytes()).unwrap();
            }
        });
        (at, t)
    }

    #[test]
    fn sending() {
        let m = Mail { from: "vmpire@host.example".into(), to: "root".into(), subject: "Hi – there".into(), text: ".\r\nhello".into(), csv: Some(("a.csv".into(), "x".into())), ..Default::default() };
        let (at, t) = server(false);
        m.send(&at).unwrap();
        let got = t.join().unwrap();
        assert!(got.starts_with("EHLO host.example\r\nMAIL FROM:<vmpire@host.example>\r\nRCPT TO:<root>\r\nDATA\r\n"));
        assert!(got.contains(&base64(b".\r\nhello")) && got.contains("filename=\"a.csv\"") && got.contains("Subject: =?UTF-8?B?"));
        let (at, t) = server(true);
        assert!(m.send(&at).unwrap_err().to_string().contains("550 no such user"));
        drop(t);
    }
}
