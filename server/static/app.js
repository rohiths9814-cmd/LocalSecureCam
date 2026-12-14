'use strict';
// LocalSecureCam dashboard: live view, a 24-hour timeline with motion, and playback.
// Everything the server sends is put on the page with textContent, never as HTML.

const $ = (id) => document.getElementById(id);
const DAY = 24 * 60 * 60;

const state = {
  csrf: null,
  cameras: [],
  current: null,      // selected camera id
  hls: null,
  liveFor: null,      // camera id live view is playing
  segments: [],
  events: [],
  playing: null,      // file name of the clip in the player
};

// ---------- helpers ----------

async function api(path, options = {}) {
  const opts = { credentials: 'same-origin', ...options, headers: { ...(options.headers || {}) } };
  if (opts.method && opts.method !== 'GET') opts.headers['X-CSRF-Token'] = state.csrf;
  const res = await fetch(path, opts);
  if (res.status === 401) {
    location.href = '/login';
    throw new Error('login required');
  }
  if (!res.ok) throw new Error(`${path} failed (${res.status})`);
  return res.status === 204 ? null : res.json();
}

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === 'class') node.className = v;
    else if (k === 'text') node.textContent = v;
    else if (k.startsWith('on')) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v);
  }
  for (const c of children) node.append(c);
  return node;
}

// Times come from the server as local "YYYY-MM-DDTHH:MM:SS".
const timeOf = (iso) => iso.split('T')[1] || '00:00:00';
const hhmm = (iso) => timeOf(iso).slice(0, 5);
const secondsOfDay = (iso) => {
  const [h, m, s] = timeOf(iso).split(':').map(Number);
  return h * 3600 + m * 60 + Math.floor(s);
};
const pct = (sec) => `${(Math.max(0, Math.min(DAY, sec)) / DAY) * 100}%`;
const statusText = {
  RECORDING: 'Recording',
  STARTING: 'Connecting',
  RECONNECTING: 'Reconnecting',
  STOPPED: 'Stopped',
  NO_STORAGE: 'Drive not mounted',
};
function fmtSize(bytes) {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  return `${Math.round(bytes / 1e3)} KB`;
}
const camera = () => state.cameras.find((c) => c.id === state.current);
const todayStr = () => {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
};
const base = () => `/api/cameras/${encodeURIComponent(state.current)}`;

// ---------- cameras ----------

function renderTabs() {
  const nav = $('cameras');
  nav.replaceChildren(
    ...state.cameras.map((c) =>
      el('button', {
        type: 'button',
        'aria-selected': String(c.id === state.current),
        onclick: () => selectCamera(c.id),
      }, el('span', { class: `dot ${c.status}` }), c.name)
    )
  );
}

function renderCameraHeader() {
  const c = camera();
  if (!c) return;
  const status = $('status');
  status.className = `status ${c.status}`;
  status.textContent = statusText[c.status] || c.status;
  const btn = $('toggle-rec');
  btn.textContent = c.enabled ? 'Stop recording' : 'Start recording';
  btn.className = c.enabled ? 'danger' : '';
  $('last-motion').textContent = c.motionEnabled
    ? (c.lastMotion ? `Last motion ${c.lastMotion.slice(0, 10) === todayStr() ? hhmm(c.lastMotion) : c.lastMotion.replace('T', ' ').slice(0, 16)}` : 'No motion yet')
    : '';
}

async function refreshCameras() {
  try {
    state.cameras = await api('/api/cameras');
  } catch {
    return;
  }
  renderTabs();
  renderCameraHeader();
  const c = camera();
  if (c && c.live && state.liveFor !== c.id) startLive();
  if (c && !c.live && state.liveFor === c.id) stopLive('Live view starts once the camera is recording.');
}

async function toggleRecording() {
  const c = camera();
  if (!c) return;
  if (c.enabled && !confirm(`Stop recording ${c.name}? Nothing will be recorded until you start it again.`)) return;
  $('toggle-rec').disabled = true;
  try {
    await api(`${base()}/${c.enabled ? 'stop' : 'start'}`, { method: 'POST' });
  } catch (e) {
    alert(e.message);
  }
  $('toggle-rec').disabled = false;
  refreshCameras();
}

async function selectCamera(id) {
  state.current = id;
  renderTabs();
  renderCameraHeader();
  startLive();
  await loadDates();
}

// ---------- live view ----------

function stopLive(message) {
  if (state.hls) {
    state.hls.destroy();
    state.hls = null;
  }
  const v = $('live');
  v.removeAttribute('src');
  v.load();
  state.liveFor = null;
  $('live-msg').textContent = message || '';
}

function startLive() {
  stopLive();
  const c = camera();
  if (!c) return;
  if (!c.live) {
    $('live-msg').textContent = 'Live view starts once the camera is recording.';
    return;
  }
  const url = `${base()}/live/index.m3u8`;
  const video = $('live');
  state.liveFor = c.id;
  if (window.Hls && window.Hls.isSupported()) {
    const hls = new window.Hls({ liveSyncDurationCount: 2, maxLiveSyncPlaybackRate: 1.5 });
    hls.on(window.Hls.Events.ERROR, (_, data) => {
      if (!data.fatal) return;
      stopLive('Live view lost the stream; retrying…');
      setTimeout(() => { if (state.current === c.id) refreshCameras(); }, 4000);
    });
    hls.loadSource(url);
    hls.attachMedia(video);
    state.hls = hls;
  } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
    video.src = url;
  } else {
    stopLive("This browser can't play live view.");
    return;
  }
  video.play().catch(() => {});
}

// ---------- recordings ----------

async function loadDates() {
  const select = $('date');
  let dates = [];
  try {
    dates = await api(`${base()}/dates`);
  } catch { /* shown below */ }
  select.replaceChildren(...dates.map((d) => el('option', { value: d, text: d === todayStr() ? `Today (${d})` : d })));
  if (!dates.length) {
    state.segments = [];
    state.events = [];
    renderTimeline();
    renderClips();
    $('clips-msg').textContent = 'No recordings for this camera yet.';
    return;
  }
  await loadDay();
}

async function loadDay() {
  const date = $('date').value;
  if (!date) return;
  const q = `?date=${encodeURIComponent(date)}`;
  const [segments, events] = await Promise.all([
    api(`${base()}/recordings${q}`).catch(() => []),
    api(`${base()}/events${q}`).catch(() => []),
  ]);
  state.segments = segments;
  state.events = events;
  renderTimeline();
  renderClips();
}

function renderTimeline() {
  const bars = $('timeline-bars');
  const blocks = [];
  for (const s of state.segments) {
    const a = secondsOfDay(s.start);
    const b = Math.max(a + 1, secondsOfDay(s.end) || DAY);
    blocks.push(el('div', { class: 'b rec', style: `left:${pct(a)};width:${pct(b - a)}` }));
  }
  for (const e of state.events) {
    const a = secondsOfDay(e.start);
    const b = Math.max(a + 30, secondsOfDay(e.end));
    blocks.push(el('div', {
      class: 'b motion',
      style: `left:${pct(a)};width:${pct(b - a)}`,
      title: `Motion ${hhmm(e.start)}–${hhmm(e.end)}${e.ongoing ? ' (ongoing)' : ''}`,
    }));
  }
  bars.replaceChildren(...blocks);

  const hours = $('timeline-hours');
  if (!hours.childElementCount) {
    for (let h = 0; h <= 24; h += 3) {
      hours.append(el('span', { style: `left:${pct(h * 3600)}`, text: h === 24 ? '' : `${String(h).padStart(2, '0')}:00` }));
    }
  }
}

function playFromTimeline(event) {
  const rect = $('timeline').getBoundingClientRect();
  const sec = ((event.clientX - rect.left) / rect.width) * DAY;
  const seg = state.segments.find((s) => secondsOfDay(s.start) <= sec && sec < secondsOfDay(s.end))
    || state.segments.find((s) => secondsOfDay(s.start) >= sec);
  if (!seg) return;
  playSegment(seg, Math.max(0, sec - secondsOfDay(seg.start)));
}

function renderClips() {
  const onlyMotion = $('motion-only').checked;
  const list = state.segments.filter((s) => !onlyMotion || s.motion).slice().reverse();
  $('clips').replaceChildren(
    ...list.map((s) =>
      el('li', { class: s.file === state.playing ? 'playing' : '', 'data-file': s.file },
        el('button', { type: 'button', text: `${hhmm(s.start)}–${hhmm(s.end)}`, onclick: () => playSegment(s, 0) }),
        s.motion ? el('span', { class: 'badge', text: 'Motion' }) : '',
        el('span', { class: 'size', text: fmtSize(s.sizeBytes) }),
        el('a', { href: `${base()}/recordings/${encodeURIComponent(s.file)}?download=1`, text: 'Download' }))
    )
  );
  $('clips-msg').textContent = list.length ? '' : (onlyMotion ? 'No motion on this day.' : 'No recordings on this day.');
}

function playSegment(seg, offset) {
  const player = $('player');
  state.playing = seg.file;
  player.src = `${base()}/recordings/${encodeURIComponent(seg.file)}`;
  player.addEventListener('loadedmetadata', () => {
    if (offset > 0) player.currentTime = offset;
    player.play().catch(() => {});
  }, { once: true });
  $('now-playing').textContent = `Playing ${seg.start.replace('T', ' ')}`;
  for (const li of $('clips').children) li.classList.toggle('playing', li.dataset.file === seg.file);
  showCursor(secondsOfDay(seg.start) + offset);
}

function showCursor(sec) {
  let cursor = document.querySelector('#timeline-bars .cursor');
  if (!cursor) {
    cursor = el('div', { class: 'b cursor' });
    $('timeline-bars').append(cursor);
  }
  cursor.style.left = pct(sec);
}

// Keep playing into the next clip.
function playNext() {
  const i = state.segments.findIndex((s) => s.file === state.playing);
  if (i >= 0 && i + 1 < state.segments.length) playSegment(state.segments[i + 1], 0);
}

// ---------- health ----------

function ago(iso) {
  if (!iso) return 'never';
  const then = new Date(iso);
  const mins = Math.round((Date.now() - then.getTime()) / 60000);
  if (mins < 1) return 'just now';
  if (mins < 60) return `${mins} min ago`;
  if (mins < 24 * 60) return `${Math.floor(mins / 60)} h ${mins % 60} min ago`;
  return iso.replace('T', ' ').slice(0, 16);
}

function renderHealth(h) {
  const s = h.storage;
  $('disk').textContent = !s.ready
    ? 'Recording drive not mounted'
    : (s.freePercent == null ? '' : `Disk ${s.freePercent}% free`);
  $('health-sum').className = `status ${h.ok ? 'RECORDING' : 'NO_STORAGE'}`;
  $('health-sum').textContent = h.ok ? 'All good' : 'Needs attention';

  const rows = h.cameras.map((c) => {
    const state = !c.wanted ? 'Stopped on purpose' : (c.problem || statusText[c.status] || c.status);
    const facts = [
      `last video ${ago(c.lastWrite)}`,
      `${c.clipsToday} clips today (${fmtSize(c.bytesToday)})`,
      `${c.restarts} restart${c.restarts === 1 ? '' : 's'}`,
    ];
    const li = el('li', { class: c.ok ? '' : 'bad' },
      el('span', { class: `dot ${c.status}` }),
      el('strong', { text: c.name }),
      el('span', { text: state }),
      el('span', { class: 'muted', text: facts.join(' · ') }));
    if (c.lastError) {
      li.append(el('span', { class: 'err', text: `Last error ${c.lastErrorAt ? hhmm(c.lastErrorAt) : ''}: ${c.lastError}` }));
    }
    return li;
  });
  const space = s.freeBytes != null ? `${fmtSize(s.freeBytes)} free of ${fmtSize(s.totalBytes)} (${s.freePercent}%)` : 'size unknown';
  rows.push(el('li', { class: s.ready && !s.low ? '' : 'bad' },
    el('span', { class: `dot ${s.ready && !s.low ? 'RECORDING' : 'NO_STORAGE'}` }),
    el('strong', { text: 'Drive' }),
    el('span', { text: !s.ready ? 'Not mounted' : (s.low ? 'Nearly full' : 'OK') }),
    el('span', { class: 'muted', text: `${s.path} · ${space}` })));
  $('health-list').replaceChildren(...rows);

  const a = h.alerts;
  const services = a.services.map((x) => (x === 'telegram' ? 'Telegram' : 'ntfy')).join(' and ');
  let text;
  if (!a.services.length) text = 'Alerts aren\'t set up. See the README to add Telegram or ntfy.';
  else if (!a.enabled) text = `Alerts are off (${services} is set up; turn on alerts.enabled to use it).`;
  else text = `Alerts on, via ${services}${a.motionHours ? `; motion alerts ${a.motionHours}` : ''}. Last sent ${ago(a.lastSent)}.`;
  if (a.lastError) text += ` Last failure ${ago(a.lastErrorAt)}: ${a.lastError}`;
  $('alerts-msg').textContent = text;
  $('test-alert').hidden = !a.services.length;
  $('uptime').textContent = `Version ${h.version}, running ${Math.floor(h.uptimeSeconds / 3600)} h ${Math.floor((h.uptimeSeconds % 3600) / 60)} min`;
}

async function refreshHealth() {
  try {
    renderHealth(await api('/api/health'));
  } catch { /* ignore */ }
}

async function sendTestAlert() {
  const c = camera();
  const btn = $('test-alert');
  btn.disabled = true;
  $('test-result').textContent = 'Sending…';
  try {
    const res = await fetch(`/api/alerts/test${c ? `?camera=${encodeURIComponent(c.id)}` : ''}`, {
      method: 'POST', credentials: 'same-origin', headers: { 'X-CSRF-Token': state.csrf },
    });
    const body = await res.json().catch(() => ({}));
    $('test-result').textContent = res.ok ? `${body.message}.` : `Not sent: ${body.error || res.status}`;
  } catch (e) {
    $('test-result').textContent = `Not sent: ${e.message}`;
  } finally {
    btn.disabled = false;
    refreshHealth();
  }
}

// ---------- start ----------

async function init() {
  const session = await api('/api/session');
  state.csrf = session.csrfToken;
  state.cameras = await api('/api/cameras');
  $('logout').addEventListener('click', async () => {
    try { await api('/logout', { method: 'POST' }); } finally { location.href = '/login'; }
  });
  $('toggle-rec').addEventListener('click', toggleRecording);
  $('date').addEventListener('change', loadDay);
  $('motion-only').addEventListener('change', renderClips);
  $('timeline').addEventListener('click', playFromTimeline);
  $('player').addEventListener('ended', playNext);
  $('test-alert').addEventListener('click', sendTestAlert);
  $('player').addEventListener('timeupdate', () => {
    const seg = state.segments.find((s) => s.file === state.playing);
    if (seg) showCursor(secondsOfDay(seg.start) + $('player').currentTime);
  });

  if (state.cameras.length) await selectCamera(state.cameras[0].id);
  refreshHealth();
  setInterval(refreshCameras, 5000);
  setInterval(refreshHealth, 30000);
  // Pick up new clips and motion on today's page.
  setInterval(() => { if ($('date').value === todayStr()) loadDay(); }, 60000);
}

init().catch((e) => { $('live-msg').textContent = `Couldn't load the dashboard: ${e.message}`; });
