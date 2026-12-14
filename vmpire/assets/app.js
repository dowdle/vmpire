// Upload progress for the ISO form (kept out of the pages for the
// Content-Security-Policy).
document.addEventListener("htmx:xhr:progress", (e) => {
  const p = document.getElementById("upload-progress");
  if (p && e.detail.lengthComputable) {
    p.hidden = false;
    p.value = (e.detail.loaded / e.detail.total) * 100;
  }
});
document.addEventListener("htmx:afterRequest", () => {
  const p = document.getElementById("upload-progress");
  if (p) { p.hidden = true; p.value = 0; }
});

// Clear the Add user form after the account was added.
document.addEventListener('htmx:afterSwap', (e) => {
  const form = e.detail.requestConfig && e.detail.requestConfig.elt;
  if (form && form.matches && form.matches('form.adduser') && !document.querySelector('#user-list .notice.error')) {
    form.reset();
  }
});
