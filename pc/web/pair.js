const code = document.querySelector('#code'), msg = document.querySelector('#msg');
let busy = false;
async function go() {
  if (busy || !/^\d{6}$/.test(code.value)) return;
  busy = true;
  msg.textContent = 'Pairing…';
  try {
    const r = await fetch('/pair', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify({code: code.value})});
    if (r.ok) return location.reload();
    msg.textContent = await r.text();
  } catch { msg.textContent = 'Could not reach the PC. Try again.'; }
  code.value = '';
  code.focus();
  busy = false;
}
code.oninput = go;
document.querySelector('form').onsubmit = e => { e.preventDefault(); go(); };
