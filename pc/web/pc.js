const $ = s => document.querySelector(s);
const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
let st, timer, hide, guilds = false, typing = false, all = [];
const cache = {};
function say(t) { const m = $('#msg'); m.textContent = t; m.hidden = false; clearTimeout(hide); hide = setTimeout(() => { m.hidden = true; }, 3500); }
async function call(path, body) {
  try {
    const r = await fetch(path, body === undefined ? {} : {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
    if (!r.ok) throw new Error(await r.text() || 'Could not complete that');
    return r.status === 204 ? true : await r.json();
  } catch (e) { say(e instanceof TypeError ? 'Tapwing is not responding. Check that it is running.' : e.message); return null; }
}
const save = async c => { if (await call('/pc/settings', c)) say('Saved'); await load(); };
const outs = (id, change) => save({outputs: Object.fromEntries(st.outputs.map(o => [o.id, {name: o.name, hidden: o.hidden, ...(o.id === id ? change : {})}]))});

async function load() {
  const s = await call('/pc/state');
  if (!s) return;
  st = s;
  $('#where').textContent = s.ip ? `On the tablet, open http://${s.ip}:3301 and type the code you get here.${s.apk ? ` To install the app, open http://${s.ip}:3301/app.` : ''}` : 'This PC is not connected to a network.';
  $('#devices').replaceChildren(...s.devices.map(d => el('div', {className: 'row'}, el('span', {textContent: d.name}),
    el('button', {className: 'b s', textContent: 'Unpair', onclick: async () => { if (await call('/pc/unpair', {id: d.id})) say('Unpaired'); load(); }}))));
  $('#ds').textContent = !s.discord.connected ? 'Not connected: ' + (s.discord.error || 'connecting') : s.discord.stream ? 'Connected, with camera and screen authorized.'
    : 'Connected. Using the camera and sharing your screen from the tablet needs one more permission: press the button and Discord shows a window to accept it.';
  $('#sps').textContent = s.spotify.on ? 'Connected. On the tablet, tap the album cover to choose music.' : 'Choose music from the tablet. You set this up once and the session stays on this PC: there is no sign-in on the tablet.';
  $('#spn').hidden = s.spotify.on; $('#spx').hidden = !s.spotify.on; $('#spr').textContent = s.spotify.redirect;
  if (!$('#spc').value) $('#spc').value = s.spotify.client;
  $('#boot').checked = s.startup;
  if (!typing) { $('#dn').hidden = s.discord.connected || !/Not set up yet/.test(s.discord.error || ''); $('#dx').hidden = !$('#dn').hidden; }
  $('#auth').hidden = !s.discord.connected || s.discord.stream;
  servers();
  $('#games').replaceChildren(...s.games.map(g => el('label', {className: 'g'},
    el('input', {type: 'checkbox', checked: s.shown.includes(g.id), onchange: e => save({games: e.target.checked ? [...st.shown, g.id] : st.shown.filter(x => x !== g.id)})}), g.name)));
  $('#outs').replaceChildren(...s.outputs.map(o => el('div', {className: 'row'}, el('span', {textContent: o.full}),
    el('input', {type: 'text', value: o.name, maxLength: 30, ariaLabel: 'Name of ' + o.full, onchange: e => outs(o.id, {name: e.target.value.trim()})}),
    el('input', {type: 'checkbox', checked: !o.hidden, ariaLabel: 'Show ' + o.full, onchange: e => outs(o.id, {hidden: !e.target.checked})}))));
  if (s.discord.connected && !guilds) {
    guilds = true;
    const g = await call('/pc/servers');
    if (g) { all = g.sort((a, b) => a.name.localeCompare(b.name)); servers(); } else guilds = false;
  }
}

$('#new').onclick = async () => {
  const c = await call('/pc/code', {});
  if (!c) return;
  const end = Date.now() + c.seconds * 1000, before = st?.devices.length ?? 0;
  $('#big').textContent = c.code; $('#big').hidden = $('#left').hidden = false;
  clearInterval(timer);
  let n = 0;
  const tick = async () => {
    const left = Math.max(0, Math.round((end - Date.now()) / 1000));
    $('#left').textContent = `Expires in ${left} seconds`;
    if (++n % 3 === 0) await load();
    const done = (st?.devices.length ?? 0) > before;
    if (!left || done) { clearInterval(timer); $('#big').hidden = $('#left').hidden = true; if (done) say('Device paired'); }
  };
  tick(); timer = setInterval(tick, 1000);
};
$('#auth').onclick = async () => { if (await call('/pc/authorize', {})) { say('Accept the permission in the Discord window'); setTimeout(load, 15000); } };
$('#dx').onclick = () => { typing = true; $('#dn').hidden = false; $('#dx').hidden = true; };
$('#db').onclick = async () => {
  if (!await call('/pc/discord', {client: $('#dc').value, secret: $('#dk').value})) return;
  $('#dk').value = ''; typing = false;
  say('Accept the permission in the Discord window');
  await load(); setTimeout(load, 8000); setTimeout(load, 20000);
};
$('#spb').onclick = async () => { const r = await call('/pc/spotify', {client: $('#spc').value}); if (r) location.href = r.url; };
$('#spx').onclick = async () => { if (await call('/pc/spotify/disconnect', {})) say('Disconnected'); load(); };
$('#boot').onchange = async e => { if (await call('/pc/startup', {on: e.target.checked})) say('Saved'); load(); };
$('#quit').onclick = async () => { if (await call('/pc/quit', {})) { clearInterval(timer); $('main').replaceChildren(el('h1', {textContent: 'Tapwing is closed'}), el('p', {textContent: 'You can close this tab now.'})); } };
const change = (id, main) => save({servers: st.servers.map(x => x.id === id ? {...x, main} : x)});
function servers() {
  $('#servers').replaceChildren(...st.servers.map(s => {
    const pick = el('select', {ariaLabel: 'Room of ' + s.name + ' when nobody is around', disabled: true, onchange: e => change(s.id, e.target.value)}, new Option('Loading rooms'));
    channels(s.id).then(c => {
      if (!c?.length) { pick.replaceChildren(new Option(c ? 'No voice rooms' : 'Could not read the rooms')); return; }
      pick.replaceChildren(...c.map(x => new Option(x.name, x.id)));
      pick.value = c.some(x => x.id === s.main) ? s.main : c[0].id;
      pick.disabled = false;
    });
    return el('div', {className: 'row'}, el('span', {textContent: s.name}), el('label', {className: 'pick'}, 'When empty', pick),
      el('button', {className: 'b s', textContent: 'Remove', onclick: () => save({servers: st.servers.filter(x => x.id !== s.id)})}));
  }));
  const left = all.filter(g => !st.servers.some(s => s.id === g.id)), full = st.servers.length >= 8;
  const now = $('#gs').value;
  $('#gs').replaceChildren(new Option(full ? 'You already chose 8 servers' : 'Choose a server', ''), ...left.map(g => new Option(g.name, g.id)));
  $('#gs').value = left.some(g => g.id === now) ? now : '';
  $('#gs').disabled = full;
  $('#add').disabled = full || !$('#gs').value;
}
async function channels(id) {
  const c = cache[id] ?? await call('/pc/rooms/' + id);
  if (c) cache[id] = c;
  return c;
}
$('#gs').onchange = e => { $('#add').disabled = !e.target.value; };
$('#add').onclick = () => {
  const o = $('#gs').selectedOptions[0];
  if (o?.value) save({servers: [...st.servers, {id: o.value, name: o.text, main: null}]});
};
load();
