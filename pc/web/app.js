const $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
const ic = n => `<svg class="ic"><use href="/web/icons.svg#${n}"/></svg>`;
const setIc = (el, n) => el.querySelector('use').setAttribute('href', '/web/icons.svg#' + n);
const cdn = u => /^https:\/\/cdn\.discordapp\.com\//.test(u || '');
const hue = s => [...String(s)].reduce((a, c) => (a * 31 + c.charCodeAt(0)) % 360, 7);
const letter = s => `<span class="l" style="background:hsl(${hue(s)} 55% 45%)">${esc([...String(s || '?')][0].toUpperCase())}</span>`;
const face = (url, name) => cdn(url) ? `<img alt="" src="${esc(url)}" data-n="${esc(name)}">` : letter(name);
// If an image fails to load, the initial stays.
document.addEventListener('error', e => { const n = e.target.dataset?.n; if (n !== undefined) e.target.outerHTML = letter(n); else if (e.target.dataset?.gone !== undefined) e.target.remove(); }, true);

const fit = () => { const k = Math.min(innerWidth / 1280, innerHeight / 800); $('#stage').style.transform = `translate(${(innerWidth - 1280 * k) / 2}px,${(innerHeight - 800 * k) / 2}px) scale(${k})`; };
addEventListener('resize', fit); fit();
addEventListener('contextmenu', e => e.preventDefault());

// ---- Connection ----
let ws, wait = 500, retry;
const S = {};
const draw = {};
const send = m => { if (ws?.readyState === 1) ws.send(JSON.stringify(m)); };
function open() {
  clearTimeout(retry);
  if (document.hidden || (ws && ws.readyState < 2)) return;
  const me = ws = new WebSocket(`ws://${location.host}/ws`);
  me.onopen = () => { wait = 500; };
  me.onmessage = e => {
    if (me !== ws) return;
    const {t, d} = JSON.parse(e.data);
    $('#off').hidden = true;
    S[t] = d;
    draw[t]?.(d);
  };
  me.onclose = async () => {
    if (me !== ws) return;
    $('#off').hidden = false;
    // If it was unpaired on the PC, ask for the code again.
    const r = await fetch('/ws').catch(() => null);
    if (r?.status === 401) return location.reload();
    if (me === ws) { clearTimeout(retry); retry = setTimeout(open, wait); wait = Math.min(wait * 2, 5000); }
  };
}
// With the tablet locked it disconnects, so the PC stops measuring.
document.addEventListener('visibilitychange', () => { if (document.hidden) { const w = ws; ws = null; w?.close(); $('#off').hidden = false; } else open(); });

// While dragging, send at most 20 times a second, and always the last value.
const queued = {};
function slide(key, m) {
  const q = queued[key] ??= {};
  q.m = m; q.at = Date.now();
  q.t ??= setTimeout(() => { q.t = null; send(q.m); }, 50);
}
const held = key => Date.now() - (queued[key]?.at ?? 0) < 700;

// If the PC program restarted, it may bring a new screen.
let boot;
draw.boot = b => { if (boot && boot !== b) location.reload(); boot = b; };

let toastT;
draw.notice = t => { const e = $('#toast'); e.textContent = t; e.classList.add('on'); clearTimeout(toastT); toastT = setTimeout(() => e.classList.remove('on'), 4000); };

// ---- Games ----
const POS = {'steam:730': '100% 30%', 'steam:252950': '62% 60%', 'steam:761890': '90% 30%', 'steam:1422450': '50% 20%'};
const TINT = {'steam:730': ['#2a1808', '#ffab2e'], 'riot:league_of_legends': ['#04252d', '#e3bd68']};
const art = (g, k) => `/art/${encodeURIComponent(g.id)}/${k}`;
const store = {get: () => { try { return localStorage.game; } catch { return null; } }, set: v => { try { localStorage.game = v; } catch { } }};
let cur = store.get(), ran = null, look = '', strip = '';

/** An image's dominant colour: dark background and vivid accent. */
function tint(img) {
  const c = document.createElement('canvas'); c.width = 48; c.height = 16;
  const x = c.getContext('2d', {willReadFrequently: true}); x.drawImage(img, 0, 0, 48, 16);
  const p = x.getImageData(0, 0, 48, 16).data, bins = Array(24).fill(0);
  for (let i = 0; i < p.length; i += 4) {
    const [r, g, b] = [p[i], p[i + 1], p[i + 2]], hi = Math.max(r, g, b), d = hi - Math.min(r, g, b);
    if (d < 30) continue;
    const h = hi === r ? ((g - b) / d + 6) % 6 : hi === g ? (b - r) / d + 2 : (r - g) / d + 4;
    bins[Math.floor(h * 4) % 24] += d * hi;
  }
  const top = Math.max(...bins), h = top ? bins.indexOf(top) * 15 + 7 : 220;
  return [`hsl(${h} 50% 10%)`, `hsl(${h} 90% 66%)`];
}
function dress(g) {
  const kind = g.hero ? 'hero' : g.cover ? 'cover' : '', key = g.id + kind;
  $('#play span').textContent = g.running ? 'Back to game' : 'Play';
  setIc($('#play'), g.running ? 'game-controller' : 'play');
  if (key === look) return;
  look = key;
  const h = $('#hero'), st = $('#stage').style, amb = $('#amb').getContext('2d');
  const colors = ([deep, acc]) => { st.setProperty('--deep', deep); st.setProperty('--acc', acc); };
  h.classList.remove('in');
  h.style.backgroundImage = 'none'; amb.clearRect(0, 0, 32, 20);
  $('#logo').hidden = !g.logo; if (g.logo) $('#logo').src = art(g, 'logo');
  $('#logotxt').textContent = g.logo ? '' : g.name;
  if (!kind) return colors(['#14141f', '#9fa8ff']);
  const img = new Image();
  img.onload = () => {
    if (look !== key) return;
    colors(TINT[g.id] || tint(img));
    // Shrunk to 32x20 and stretched, it looks blurred at no cost to the tablet.
    amb.drawImage(img, 0, 0, 32, 20);
    h.style.backgroundImage = `url("${img.src}")`;
    h.className = g.hero ? 'in' : 'icon in';
    h.style.backgroundPosition = g.hero ? POS[g.id] || '70% 25%' : '460px 10px';
  };
  img.src = art(g, kind);
}
draw.games = l => {
  $('#game').hidden = !l.length;
  if (!l.length) return;
  // When a game opens, the screen switches to it.
  const now = l.filter(g => g.running).map(g => g.id), fresh = now.find(id => !ran?.includes(id));
  if (fresh && (ran || !now.includes(cur))) cur = fresh;
  ran = now;
  const g = l.find(g => g.id === cur) || l[0];
  cur = g.id;
  const sig = JSON.stringify(l.map(g => [g.id, g.running]));
  if (sig !== strip) {
    strip = sig;
    $('#games').innerHTML = l.map(g => `<button data-id="${esc(g.id)}" aria-label="${esc(g.name)}" style="background:${g.hero ? `url('${art(g, 'hero')}') ${POS[g.id] || 'center'}/cover` : g.id === 'riot:league_of_legends' ? 'radial-gradient(circle,#1c8792,#052a33)' : `hsl(${hue(g.id)} 45% 28%)`}">${g.logo || g.cover ? `<img alt="" data-gone src="${art(g, g.logo ? 'logo' : 'cover')}"${g.id === 'steam:730' ? ' style="filter:brightness(0) invert(1) drop-shadow(0 2px 5px #000)"' : ''}>` : `<span>${esc(g.name)}</span>`}${g.running ? '<u></u>' : ''}</button>`).join('');
  }
  $$('#games button').forEach(b => b.setAttribute('aria-pressed', b.dataset.id === cur));
  dress(g);
};
$('#games').onclick = e => { const b = e.target.closest('button'); if (b) { cur = b.dataset.id; store.set(cur); draw.games(S.games); } };
$('#play').onclick = () => { const g = S.games?.find(g => g.id === cur); if (g) { send({to: 'game', id: g.id}); if (!g.running) draw.notice('Opening ' + g.name); } };

// ---- Discord ----
let sel = null, faces = '', lobby = '', logo = null;
const discord = (what, more) => send({to: 'discord', do: what, ...more});
draw.discord = d => {
  const r = d.room, mic = !d.mute && !d.deaf;
  $('#dc').classList.toggle('out', !r);
  $('#gn').textContent = r?.guild_name || 'Discord';
  $('#chn').textContent = !d.connected ? 'Not connected' : !r ? 'Choose a room to join' : d.sharing ? `${r.name}, sharing ${d.sharing}` : `${r.name}, ${r.people.length === 1 ? 'just you' : r.people.length + ' in the room'}`;
  const icon = r?.guild_icon || '';
  if (icon !== logo) { logo = icon; $('.srv').innerHTML = cdn(icon) ? face(icon, r.guild_name) : ic('discord-logo'); }
  $('.ping').hidden = !r || !d.ping; $('.ping span').textContent = d.ping + ' ms';
  if (r) room(d, r); else { faces = ''; $('#sheet').hidden = true; rooms(d); }
  const m = $('#mic'); m.className = 'key ' + (mic ? 'on' : 'no'); setIc(m, mic ? 'microphone' : 'microphone-slash');
  m.querySelector('span').textContent = mic ? 'Mic on' : 'Muted';
  $('#deaf').className = 'key ' + (d.deaf ? 'no' : ''); $('#deaf span').textContent = d.deaf ? 'Deafened' : 'Audio';
  $('#cam').className = 'key ' + (d.camera ? 'on' : '');
  $('#share').className = 'key ' + (d.sharing ? 'on' : ''); $('#share span').textContent = d.sharing ? 'Stop sharing' : 'Share';
};
function room(d, r) {
  const people = [...r.people].sort((a, b) => (b.id === d.me) - (a.id === d.me));
  const sig = JSON.stringify(people.map(p => [p.id, p.name, p.avatar]));
  if (sig !== faces) {
    faces = sig;
    $('#room').innerHTML = people.map(p => `<button class="pc" data-id="${esc(p.id)}"><div class="av">${face(p.avatar, p.name)}<span class="bad">${ic('microphone-slash')}</span></div><b>${esc(p.id === d.me ? 'You' : p.name)}</b><small></small></button>`).join('');
  }
  const others = people.filter(p => p.id !== d.me);
  if (!others.some(p => p.id === sel)) sel = others[0]?.id ?? null;
  $$('#room .pc').forEach((b, i) => {
    const p = people[i], me = p.id === d.me, quiet = me ? d.mute || d.deaf : p.muted || p.local_mute;
    b.classList.toggle('sel', p.id === sel); b.classList.toggle('mute', quiet); b.classList.toggle('talk', p.speaking && !quiet);
    b.querySelector('.bad').hidden = !quiet;
    b.querySelector('small').textContent = p.local_mute ? 'Muted by you' : quiet ? 'Muted' : p.speaking ? 'Speaking' : me ? 'Connected' : p.volume + '%';
  });
  const p = others.find(p => p.id === sel);
  $('#one').style.visibility = p ? '' : 'hidden';
  if (!p) return;
  $('#one label').textContent = p.name + ' volume';
  $('#lm').innerHTML = ic(p.local_mute ? 'speaker-slash' : 'speaker-high'); $('#lm').setAttribute('aria-pressed', p.local_mute);
  if (!held('user')) uv(p.volume);
}
function uv(v) { const u = $('#uv'); u.value = v; u.style.setProperty('--v', v / 2 + '%'); $('#one output').textContent = v + '%'; }
function roomCard(s, r) {
  const n = r.people.length;
  return `<button class="ch${n ? '' : ' nobody'}" data-id="${esc(r.id)}">${face(s.icon, s.name)}<span class="who"><b>${esc(s.name)}</b><small>${n ? n + ' in ' + esc(r.name) : esc(r.name) + ', empty'}</small></span><span class="fac">${r.people.slice(0, 4).map(p => face(p.avatar, p.name)).join('')}${n > 4 ? `<i>+${n - 4}</i>` : ''}</span><em>Join</em></button>`;
}
function rooms(d) {
  const html = !d.connected ? `<p class="empty"><b>Discord is not connected</b>${esc(d.error || 'Connecting')}${/Not set up yet/.test(d.error) ? '' : '. It retries by itself.'}</p>`
    : !d.lobby ? '<p class="empty"><b>Looking for people</b>Checking the rooms in your servers.</p>'
    : !d.lobby.length ? '<p class="empty"><b>Choose your servers</b>On the PC, open localhost:3301/pc and add them. You will see here which rooms have people.</p>'
    : d.lobby.flatMap(s => s.rooms.map(r => roomCard(s, r))).join('') || '<p class="empty"><b>No rooms in sight</b>Discord showed no voice rooms in your servers.</p>';
  if (html !== lobby) { lobby = html; $('#lobby').innerHTML = html; }
}
$('#room').onclick = e => { const b = e.target.closest('.pc'); if (b && b.dataset.id !== S.discord.me) { sel = b.dataset.id; queued.user = null; draw.discord(S.discord); } };
$('#uv').oninput = e => { const v = +e.target.value; uv(v); slide('user', {to: 'discord', do: 'volume', user: sel, percent: v}); };
$('#lm').onclick = () => { const p = S.discord.room?.people.find(p => p.id === sel); if (p) discord('local_mute', {user: sel, on: !p.local_mute}); };
$('#lobby').onclick = e => { const b = e.target.closest('.ch'); if (b) { draw.notice('Joining the room'); discord('join', {room: b.dataset.id}); } };
$('#mic').onclick = () => discord('mic');
$('#deaf').onclick = () => discord('deafen');
$('#cam').onclick = () => discord('camera');
$('#leave').onclick = () => discord('leave');

$('#share').onclick = () => {
  const d = S.discord;
  if (d.sharing) return discord('share_stop');
  if (!d.stream_access) return draw.notice('Discord needs one more permission: authorize it on the PC, at localhost:3301/pc');
  $('#shs').textContent = 'One tap and it starts in ' + d.room.name; $('#wins').innerHTML = ''; $('#sheet').hidden = false;
  send({to: 'windows'});
};
draw.windows = l => {
  $('#wins').innerHTML = l.map(w => {
    const g = w.game && S.games?.find(g => g.id === w.game && g.hero);
    return `<button data-id="${w.id}"><div class="th" style="background:${w.game ? 'linear-gradient(#ffcb5c,#ef7f1a)' : 'linear-gradient(#7f8cff,#3a42bd)'}">${ic(w.game ? 'game-controller' : 'app-window')}${g ? `<img alt="" src="${art(g, 'hero')}" style="object-position:${POS[g.id] || 'center'}">` : `<img alt="" data-gone src="/window/${w.id}?${Date.now()}">`}</div><b>${esc(w.app)}</b><small>${w.game ? 'Running game' : esc(w.title)}</small></button>`;
  }).join('') || '<p class="empty"><b>No open windows</b></p>';
};
$('#wins').onclick = e => { const b = e.target.closest('button'); if (b) { send({to: 'share', window: +b.dataset.id}); $('#sheet').hidden = true; draw.notice('Getting ready: ' + b.querySelector('b').textContent + '…'); } };
$('#mon1').onclick = () => { send({to: 'share_screen'}); $('#sheet').hidden = true; draw.notice('Getting the first monitor ready…'); };
$('#pick').onclick = () => { send({to: 'share_pick'}); $('#sheet').hidden = true; };
$('#shx').onclick = () => { $('#sheet').hidden = true; };

// ---- Sound ----
const LOOK = {
  general: ['speaker-high', '#ffffff', '#a9acc4'], game: ['game-controller', '#ffcb5c', '#ef7f1a'], discord: ['discord-logo', '#97a0ff', '#4b55e6'],
  spotify: ['spotify-logo', '#5bf091', '#12a04a'], browser: ['globe', '#6fdcff', '#1687d9'], steam: ['steam-logo', '#9fc3e6', '#3b6ea5'], other: ['app-window', '#ff9fc6', '#d8487f'],
};
let pageN = 0, fads = '', outs = '';
draw.sound = m => {
  const pages = Math.max(1, Math.ceil(m.apps.length / 4)); pageN %= pages;
  $('#pg').hidden = pages < 2;
  const list = [{id: '', name: 'Master', kind: 'general', volume: m.volume, muted: m.muted}, ...m.apps.slice(pageN * 4, pageN * 4 + 4)];
  const sig = JSON.stringify(list.map(a => [a.id, a.kind]));
  if (sig !== fads) {
    fads = sig;
    $('#fad').innerHTML = list.map(a => { const [i, x, y] = LOOK[a.kind]; return `<div class="f" data-id="${esc(a.id)}" style="--a:${x};--b:${y}"><input type="range" min="0" max="100" aria-label="${esc(a.name)} volume"><div class="track"><div class="fill"><div class="vu"></div></div><b></b>${ic(i)}</div><button aria-label="Mute ${esc(a.name)}">${esc(a.name)}</button></div>`; }).join('');
  }
  $$('.f').forEach((e, i) => { const a = list[i]; e.classList.toggle('m', a.muted); if (!held('f' + a.id)) fader(e, a.volume, a.muted); });
  const o = JSON.stringify(m.outputs);
  if (o !== outs) {
    outs = o;
    $('.seg').innerHTML = m.outputs.map(o => `<button data-id="${esc(o.id)}" aria-pressed="${o.current}">${m.outputs.length < 3 ? ic(/headphone|auricular|headset|hyperx/i.test(o.name) ? 'headphones' : 'speaker-hifi') : ''}<span>${esc(o.name)}</span></button>`).join('');
  }
};
function fader(e, v, muted) { e.querySelector('input').value = v; e.querySelector('.fill').style.transform = `translateY(${100 - v}%)`; e.querySelector('.track b').textContent = muted ? 'Muted' : v; }
draw.levels = l => $$('.f').forEach(e => { const v = e.dataset.id ? l.apps[e.dataset.id] : l.master; e.querySelector('.vu').style.transform = `scaleY(${(v || 0) / 100})`; });
$('#fad').oninput = e => {
  const f = e.target.closest('.f'), id = f.dataset.id, percent = +e.target.value;
  if (f.classList.contains('m')) { f.classList.remove('m'); mute(id, false); }
  fader(f, percent, false);
  slide('f' + id, id ? {to: 'audio', do: 'app', app: id, percent} : {to: 'audio', do: 'master', percent});
};
const mute = (id, on) => send(id ? {to: 'audio', do: 'app_mute', app: id, on} : {to: 'audio', do: 'master_mute', on});
$('#fad').onclick = e => { const b = e.target.closest('button'); if (b) { const f = b.closest('.f'); queued['f' + f.dataset.id] = null; mute(f.dataset.id, !f.classList.contains('m')); } };
$('.seg').onclick = e => { const b = e.target.closest('button'); if (b && b.getAttribute('aria-pressed') !== 'true') send({to: 'audio', do: 'output', id: b.dataset.id}); };
$('#pg').onclick = () => { pageN++; draw.sound(S.sound); };

// ---- Music ----
const mmss = x => Math.floor(x / 60) + ':' + String(Math.floor(x % 60)).padStart(2, '0');
let tune = null;
draw.media = p => {
  $('.sr .t').textContent = p ? p.title : 'Nothing playing'; $('.sr .ar').textContent = p ? p.artist : 'Open Spotify and play something';
  $('#sp').classList.toggle('none', !p);
  $$('.ct button').forEach(b => b.disabled = !p); $('#seek').disabled = !p?.duration;
  const on = p?.playing; $('.pp').setAttribute('aria-label', on ? 'Pause' : 'Play'); setIc($('.pp'), on ? 'pause' : 'play');
  if (!held('seek')) place(p?.position || 0, p?.duration || 0);
  const key = p?.cover ? p.cover + p.title : '';
  if (key === tune) return;
  tune = key;
  const back = c => { $('#sp').style.background = c ? `linear-gradient(135deg,${c},color-mix(in srgb,${c} 45%,#0c0c14))` : ''; };
  if (!key) { $('#cov').innerHTML = ic('music-notes'); return back(''); }
  const img = new Image();
  img.onload = () => { if (tune === key) { $('#cov').replaceChildren(img); back(tint(img)[1].replace('90% 66%', '50% 34%')); } };
  img.onerror = () => { if (tune === key) { $('#cov').innerHTML = ic('music-notes'); back(''); } };
  img.alt = ''; img.src = `/cover/${p.cover}?${Date.now()}`;
};
function place(s, total) { const v = total ? s / total * 100 : 0; $('#seek').value = v; $('#seek').style.setProperty('--v', v + '%'); $('#t0').textContent = mmss(s); $('#t1').textContent = total ? mmss(total) : ''; }
$('#seek').oninput = e => { const total = S.media?.duration || 0, seconds = Math.round(e.target.value / 100 * total); place(seconds, total); slide('seek', {to: 'media', do: 'seek', seconds}); };
// With Spotify connected you choose here; otherwise it opens on the PC.
$('#spo').onclick = () => S.spotify ? music(true) : send({to: 'spotify'});
$('#cov').onclick = () => { if (S.spotify) music($('#mus').hidden); };
draw.spotify = on => { $('#spo span').textContent = on ? 'Choose music' : 'Open Spotify'; $('#spo').setAttribute('aria-label', on ? 'Choose music' : 'Open Spotify on the PC'); if (!on) music(false); };
let asked = 0, typing;
function music(on) {
  $('#mus').hidden = !on;
  if (!on) { $('#mq').blur(); return; }
  if (!S.library || S.library.error || Date.now() - asked > 60000) { asked = Date.now(); send({to: 'library'}); }
  $('#mq').value = ''; shelf();
}
// Covers are only requested from Spotify's servers.
const sleeve = x => /^https:\/\/[\w.-]+\.(scdn\.co|spotifycdn\.com)\//.test(x.img || '') ? `<img alt="" loading="lazy" src="${esc(x.img)}" data-n="${esc(x.name)}">` : letter(x.name);
const tiles = (t, l, round) => l?.length ? `<h3>${t}</h3><div class="tl${round ? ' ro' : ''}">${l.map(x => `<button data-u="${esc(x.uri)}" data-t="${esc(x.name)}"><span class="im">${sleeve(x)}</span><b>${esc(x.name)}</b></button>`).join('')}</div>` : '';
const songs = (t, l) => l?.length ? `<h3>${t}</h3>${l.map(x => `<button class="so" data-u="${esc(x.uri)}" data-in="${esc(x.in)}" data-t="${esc(x.name)}"><span class="im">${sleeve(x)}</span><span><b>${esc(x.name)}</b><small>${esc(x.by)}</small></span></button>`).join('')}` : '';
const fill = h => { $('#ml').innerHTML = h; $('#ml').scrollTop = 0; };
const sorry = t => `<p class="em">${esc(t)}</p>`;
function shelf() {
  const l = S.library;
  fill(!l ? sorry('Loading your music…') : l.error ? sorry(l.error) : tiles('Your playlists', l.lists) + songs('Recently played', l.recent) || sorry('No playlists yet. Search for something above.'));
}
draw.library = () => { if (!$('#mus').hidden && !$('#mq').value.trim()) shelf(); };
draw.found = f => {
  const q = $('#mq').value.trim();
  // Too late: something else is being searched already.
  if (!q || (f.q && f.q !== q)) return;
  fill(f.error ? sorry(f.error) : songs('Songs', f.tracks) + tiles('Artists', f.artists, true) + tiles('Albums', f.albums) + tiles('Playlists', f.lists) || sorry(`Nothing found for “${q}”`));
};
$('#mq').oninput = () => {
  clearTimeout(typing);
  const q = $('#mq').value.trim();
  if (!q) return shelf();
  typing = setTimeout(() => send({to: 'search', q}), 400);
};
$('#mq').onkeydown = e => { if (e.key === 'Enter') $('#mq').blur(); };
$('#mx1').onclick = () => music(false);
$('#mpc').onclick = () => send({to: 'spotify'});
$('#ml').onclick = e => {
  const b = e.target.closest('button'); if (!b) return;
  send({to: 'play', uri: b.dataset.u, in: b.dataset.in || null});
  $$('#ml .on').forEach(x => x.classList.remove('on')); b.classList.add('on');
  draw.notice('Playing ' + b.dataset.t);
};
$('.pp').onclick = () => send({to: 'media', do: 'play_pause'});
$$('.ct [data-d]').forEach(b => b.onclick = () => send({to: 'media', do: +b.dataset.d < 0 ? 'previous' : 'next'}));

// ---- PC stats ----
const hist = {c: [], g: []};
function line(el, a) { const p = a.map((v, i) => `${(40 - a.length + i) * 100 / 39},${50 - v / 2}`).join(' '), x = (40 - a.length) * 100 / 39; el.innerHTML = `<polygon points="${x},50 ${p} 100,50" fill="var(--acc)" opacity=".38"/><polyline points="${p}" fill="none" stroke="var(--acc)" stroke-width="3" vector-effect="non-scaling-stroke"/>`; }
draw.stats = s => {
  if (!s.ram.total_gb) return;
  const deg = t => t == null ? '' : t + ' °C';
  for (const [k, v, val, tmp, svg, t] of [['c', s.cpu, '#cv', '#ct', '#cg', s.cpu_temp], ['g', s.gpu, '#gv', '#gt', '#gg', s.gpu_temp]]) {
    $(tmp).textContent = deg(t); $(val).innerHTML = v == null ? '–' : v + '<small>%</small>';
    if (v == null) continue;
    hist[k].push(v); if (hist[k].length > 40) hist[k].shift(); line($(svg), hist[k]);
  }
  $('#rt').textContent = `RAM ${Math.round(s.ram.used_gb)} GB`; $('#rb').style.width = s.ram.percent + '%';
  $('#dt').textContent = `Disk ${s.disk.percent}%`; $('#db').style.width = s.disk.percent + '%';
};
const clock = () => { $('#clk').textContent = new Date().toLocaleTimeString('en-GB', {hour: '2-digit', minute: '2-digit', hour12: false}); };
clock(); setInterval(clock, 1000);

// ---- Tablet: battery, brightness and rest ----
// `Tablet` is added by the Android app; it does not exist in a regular browser.
const T = window.Tablet?.state ? window.Tablet : null;
const saved = (k, d) => { try { return {...d, ...JSON.parse(localStorage[k] || '{}')}; } catch { return d; } };
const keep = (k, v) => { try { localStorage[k] = JSON.stringify(v); } catch { } };
if (T) {
  // bright: -1 uses the tablet's own. rest: seconds untouched, 0 is never.
  const cfg = saved('tablet', {bright: -1, dim: 5, rest: 60});
  // Energy spent unplugged with the deck on screen, in use and at rest.
  let use = saved('battery', {act: {ms: 0, uAh: 0}, dim: {ms: 0, uAh: 0}, mVs: 0, n: 0});
  let last = null, now = {}, resting = false, idle, bye;
  const FULL = 7040e3; // µAh of a Galaxy Tab A9+, used if the exact charge is not reported.
  const light = () => T.brightness(resting ? cfg.dim / 100 : cfg.bright < 0 ? -1 : cfg.bright / 100);
  const setRest = on => {
    clearTimeout(idle);
    if (!on && cfg.rest) idle = setTimeout(() => setRest(true), cfg.rest * 1000);
    if (on === resting) return;
    measure();
    resting = on;
    document.body.classList.toggle('rest', on);
    clearTimeout(bye);
    $('#calm').classList.toggle('bye', !on);
    if (on) { music(false); $('#tab').hidden = true; $('#calm').hidden = false; $$('.vu').forEach(v => v.style.transform = 'scaleY(0)'); calm(); }
    // Stays invisible for a moment, so the waking tap does not hit a button underneath.
    else bye = setTimeout(() => { $('#calm').hidden = true; }, 450);
    light(); T.rest(on); send({to: 'rest', on});
  };
  // The mic can be tapped at rest without waking the screen.
  for (const e of ['pointerdown', 'input']) document.addEventListener(e, x => { if (!(resting && x.target.closest?.('#cm'))) setRest(false); }, true);
  $('#cm').onclick = () => discord('mic');
  $('#nap').onclick = () => setRest(true);

  /** Resting summary: time, music, Discord and battery. */
  function calm() {
    if (!resting) return;
    const put = (sel, t) => { const x = $('#calm ' + sel); if (x.textContent !== t) x.textContent = t; };
    const n = new Date(), day = n.toLocaleDateString('en-US', {weekday: 'long', day: 'numeric', month: 'long'});
    put('time', n.toLocaleTimeString('en-GB', {hour: '2-digit', minute: '2-digit', hour12: false}));
    put('.day', day[0].toUpperCase() + day.slice(1));
    const off = !$('#off').hidden, p = !off && S.media?.playing ? S.media : null, img = $('#cov img');
    put('.sum b', p?.title || ''); put('.sum span', p?.artist || '');
    $('#calm .sum').hidden = !p;
    const cv = $('#calm .cv'); cv.hidden = !(p && img);
    if (p && img && cv.firstChild?.src !== img.src) cv.replaceChildren(img.cloneNode());
    const d = S.discord, r = d?.room;
    // Not in a call: where people are right now.
    const busy = (d?.lobby || []).flatMap(s => s.rooms.filter(r => r.people.length).map(r => `${r.people.length} in ${r.name}, ${s.name}`));
    put('.who2', off ? 'Not connected to the PC' : r ? `${r.name}, ${r.people.length === 1 ? 'just you' : r.people.length + ' in the room'}` : busy.slice(0, 2).join('\n'));
    const m = $('#cm'), open = d && !d.mute && !d.deaf;
    m.hidden = off || !r; m.className = open ? '' : 'no'; setIc(m, open ? 'microphone' : 'microphone-slash');
    put('#cm span', d?.deaf ? 'Deafened' : open ? 'Mic on' : 'Muted');
    put('.pct', now.level == null ? '' : `Battery ${Math.round(now.level)}%${now.plugged ? ', charging' : ''}`);
  }
  for (const k of ['discord', 'media']) { const was = draw[k]; draw[k] = x => { was(x); calm(); }; }
  setInterval(calm, 1000);
  // After reconnecting, the PC does not know it is resting.
  const booted = draw.boot;
  draw.boot = b => { booted(b); if (resting) send({to: 'rest', on: true}); };

  function measure() {
    try { now = JSON.parse(T.state()); } catch { return; }
    const t = Date.now(), left = now.uAh > 0 ? now.uAh : now.level / 100 * FULL, exact = now.uAh > 0;
    if (last && !now.plugged) {
      if (last.plugged) use = {act: {ms: 0, uAh: 0}, dim: {ms: 0, uAh: 0}, mVs: 0, n: 0};
      else if (t - last.t < 90000 && exact === last.exact && !document.hidden) {
        const m = resting ? use.dim : use.act;
        m.ms += t - last.t; m.uAh += Math.max(0, last.left - left); use.mVs += now.mV; use.n++;
      }
      keep('battery', use);
    }
    last = {t, left, exact, plugged: now.plugged};
    show();
  }
  const span = h => { const m = Math.round(h * 60); return m < 60 ? m + ' min' : Math.floor(m / 60) + ' h' + (m % 60 ? ' ' + m % 60 + ' min' : ''); };
  // With under 10 minutes or no drop, the number means nothing.
  const rate = m => m.ms >= 600000 && m.uAh > 0 ? m.uAh / (m.ms / 3600000) : 0;
  const watts = r => (r / 1e6 * (use.n ? use.mVs / use.n : 3850) / 1000).toFixed(1) + ' W';
  function show() {
    const pct = Math.round(now.level ?? 0), all = {ms: use.act.ms + use.dim.ms, uAh: use.act.uAh + use.dim.uAh}, r = rate(all);
    $('#bat').hidden = false; $('#bat span').textContent = pct + '%'; $('#bat u').style.width = pct + '%';
    $('#bat').classList.toggle('plug', !!now.plugged); $('#bat').classList.toggle('low', !now.plugged && pct <= 15);
    if ($('#tab').hidden) return;
    $('.now strong').textContent = pct + '%';
    $('.now p').textContent = now.plugged ? 'Plugged in. Unplug it to measure how long it lasts.'
      : r ? `About ${span(last.left / r)} left at your current usage.` : `Measuring. ${Math.max(1, Math.ceil(10 - all.ms / 60000))} min or more to go.`;
    const each = m => rate(m) ? `${watts(rate(m))}, ${span(FULL / rate(m))} on a full charge` : 'No data yet';
    const hz = [...new Set((now.rates || []).map(Math.round))].sort((a, b) => a - b);
    $('#tab dl').innerHTML = [['In use', each(use.act)], ['At rest', each(use.dim)], ['Screen', `${Math.round(now.hz || 0)} Hz${hz.length > 1 ? `, supports ${hz.join(' and ')}` : ''}`]].map(([a, b]) => `<div><dt>${a}</dt><dd>${esc(b)}</dd></div>`).join('');
    const auto = cfg.bright < 0, b = auto ? Math.round((now.brightness || .5) * 100) : cfg.bright;
    const put = (id, v, t) => { const s = $(id); if (document.activeElement !== s || auto) s.value = v; s.style.setProperty('--v', (v - s.min) / (s.max - s.min) * 100 + '%'); s.previousElementSibling.querySelector('output').textContent = t; };
    put('#br', b, auto ? 'same as tablet' : b + '%'); put('#rb1', cfg.dim, cfg.dim + '%');
    $('#bra').hidden = auto;
    $$('.opt button').forEach(x => x.setAttribute('aria-pressed', +x.dataset.s === cfg.rest));
  }
  const change = c => { Object.assign(cfg, c); keep('tablet', cfg); setRest(false); light(); show(); };
  $('#bat').onclick = () => { music(false); $('#tab').hidden = !$('#tab').hidden; measure(); };
  $('#tabx').onclick = () => { $('#tab').hidden = true; };
  $('#br').oninput = e => change({bright: +e.target.value});
  $('#bra').onclick = () => change({bright: -1});
  // While dragging, preview the result.
  let back;
  $('#rb1').oninput = e => { change({dim: +e.target.value}); T.brightness(cfg.dim / 100); clearTimeout(back); back = setTimeout(light, 1500); };
  $('.opt').onclick = e => { const b = e.target.closest('button'); if (b) change({rest: +b.dataset.s}); };
  // Update the app with the APK the PC has.
  if (T.checkForUpdate) {
    let failed;
    const look = () => {
      let v; try { v = JSON.parse(T.version()); } catch { return; }
      $('#ver').textContent = v.version ? 'Version ' + v.version : '';
      $('#upd').hidden = !v.available; $('#upd').disabled = !!v.busy;
      $('#upd').textContent = v.busy ? 'Updating…' : v.permission ? `Update the app to ${v.available}` : 'Allow the app to update itself';
      $('#bat').classList.toggle('new', !!v.available);
      if (v.error && v.error !== failed) draw.notice(v.error);
      failed = v.error;
    };
    const search = () => { if (!resting && $('#upd').hidden) T.checkForUpdate(); };
    $('#upd').onclick = () => { T.update(); setTimeout(look, 200); };
    $('#bat').addEventListener('click', search);
    search(); look();
    setInterval(() => { if (!resting) look(); }, 2000); setInterval(search, 3600000);
  }
  measure(); light(); T.rest(false); setRest(false);
  setInterval(measure, 30000);
}

document.addEventListener('click', e => { if (e.target.closest('button')) navigator.vibrate?.(12); });
open();
