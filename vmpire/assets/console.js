// VMpire console: noVNC (from the system's novnc package) connected to the
// VM's display through vmpired.
// SPDX-License-Identifier: GPL-3.0-or-later
import RFB from '/novnc/core/rfb.js';

const $ = (id) => document.getElementById(id);
const screen = $('screen');
const url = `wss://${location.host}/vms/${screen.dataset.uuid}/console/ws`;
let rfb = null;

function status(text, bad) {
  $('status').textContent = text;
  $('status').classList.toggle('bad', !!bad);
}

function connect() {
  status('Connecting…');
  $('reconnect').hidden = true;
  rfb = new RFB(screen, url, { wsProtocols: ['binary'] });
  rfb.scaleViewport = $('scale').checked;
  rfb.background = '#16161d';
  rfb.addEventListener('connect', () => {
    status('Connected');
    rfb.focus();
  });
  rfb.addEventListener('disconnect', (e) => {
    status(e.detail.clean ? 'Disconnected (did the VM shut down?)' : 'Not connected: is the VM running?', true);
    $('reconnect').hidden = false;
    rfb = null;
  });
}

$('reconnect').addEventListener('click', connect);
$('cad').addEventListener('click', () => { rfb?.sendCtrlAltDel(); rfb?.focus(); });
$('scale').addEventListener('change', () => { if (rfb) { rfb.scaleViewport = $('scale').checked; rfb.focus(); } });
$('fullscreen').addEventListener('click', () => {
  if (document.fullscreenElement) { document.exitFullscreen(); } else { document.documentElement.requestFullscreen(); }
});
connect();
