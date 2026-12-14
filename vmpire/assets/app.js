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

// Clear an add form (data-clear-after="#list") once the addition worked.
document.addEventListener('htmx:afterSwap', (e) => {
  const form = e.detail.requestConfig && e.detail.requestConfig.elt;
  if (!form || !form.dataset || !form.dataset.clearAfter) return;
  if (!document.querySelector(form.dataset.clearAfter + ' .notice.error')) form.reset();
});
