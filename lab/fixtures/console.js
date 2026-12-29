/* Nearnet — Mars Field Browser client script */
import { connectNetwork } from './network.js';
import { renderInertHtml } from './document.js';
import { outcomes, describeOutcome, sourcePillClass, fmtBytes } from './outcomes.js';
import { createTour } from './tour.js';
import { createActions, normalizeCheckoutResult } from './actions.js';

const state = {
  mode: 'predict',
  predictEnabled: true,
  linkUp: true,
  activeDrawer: null,
  activeRoute: null,
  currentView: null,
  history: [{ type: 'home' }],
  historyIndex: 0,
  prefetchedUrls: new Set(),
  prefetchedOnlyUrls: new Set(),
  cachedUrls: new Set(),
  prefetchBytesTotal: 0,
  lastPrefetchBytes: 0,
  lastActionId: null,
  currentRevision: 0,
  lastInspect: {},
  lastSource: 'idle',
  carriageStatus: null,
  delayUs: null,
  modeReloadTimer: null,
  loadingToken: 0,
  pendingImages: new Set(),
  lastFocusedTrigger: null,
  tourDone: new Set(),
  everLive: false,
  everCache: false,
  everOfflineRead: false,
  everDelivered: false,
  everRevoked: false,
  tourAutoCollapsed: false,
  tourOpened: false,
  toastTimer: null,
};

const MODE_NAMES = {
  gateway: 'Live',
  predict: 'Cache',
  archive: 'Archive',
};

let LANDING_HTML = '';

/* ---------- Small DOM & Formatting Helpers ---------- */
const $ = (id) => document.getElementById(id);
const setText = (id, value) => { const el = $(id); if (el) el.textContent = value; };
const safeLogPath = (path) => {
  const s = String(path || '');
  const idx = s.indexOf('?');
  return idx >= 0 ? s.slice(0, idx) : s;
};
const isSafeUrl = (u) => {
  if (!u) return false;
  const trimmed = u.trim();
  return trimmed.startsWith('/') || trimmed.startsWith('https://');
};

function showToast(message) {
  const toast = $('toast');
  if (!toast) return;
  toast.textContent = message;
  toast.classList.add('visible');
  clearTimeout(state.toastTimer);
  state.toastTimer = setTimeout(() => toast.classList.remove('visible'), 4200);
}

function logEvent(msg) {
  const box = $('event-log');
  if (!box) return;
  if (box.querySelector('.empty-note')) box.textContent = '';
  const el = document.createElement('div');
  el.className = 'log-entry';
  el.textContent = `[${new Date().toISOString().slice(11, 19)}] ${msg}`;
  box.prepend(el);
}

async function postJson(url, body) {
  const resp = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  return { resp, data: await resp.json() };
}

/* ---------- Loading & Browser Chrome ---------- */
function setLoading(visible, label) {
  const viewport = $('doc-viewport');
  const indicator = $('page-loading');
  if (viewport) {
    viewport.classList.toggle('is-loading', visible);
    viewport.setAttribute('aria-busy', String(visible));
  }
  if (indicator) {
    indicator.hidden = !visible;
    if (visible) setText('loading-label', label || 'Loading…');
  }
}

function loadingMessageFor(host, path, isArchive) {
  if (isArchive) return 'Opening saved copy on Mars…';
  if (host === 'mars.test') return 'Serving from Mars…';
  if (path.startsWith('/media/')) return 'Loading media…';
  if (host === 'earth-only.test') return 'Checking access on Mars…';
  if (state.mode === 'predict') return 'Loading in Cache mode…';
  if (!state.linkUp) return 'Earth link offline — trying anyway…';
  return 'Contacting Earth through Relay…';
}

async function waitForPendingMedia() {
  if (!state.pendingImages.size) return;
  await Promise.allSettled(Array.from(state.pendingImages));
}

function updateDelayDisplay() {
  if (state.delayUs === null) return;
  const ms = 2 * Math.floor(state.delayUs / 2) / 1000;
  setText('path-delay-label', `${ms} ms one-way`);
}

function updateAddressBar(host, path) {
  const input = $('address-input');
  if (!input) return;
  input.value = `https://${host}${safeLogPath(path)}`;
}

function updateAddressBarForSearch(query, useArchive) {
  const input = $('address-input');
  if (!input) return;
  const host = useArchive ? 'archive.mars.test' : 'earth.test';
  input.value = `https://${host}/search?q=${encodeURIComponent(query)}`;
}

function updateAddressBarHome() {
  const input = $('address-input');
  if (input) input.value = 'mars://home';
}

function updateHistoryButtons() {
  const back = $('btn-back');
  const forward = $('btn-forward');
  if (back) back.disabled = state.historyIndex <= 0;
  if (forward) forward.disabled = state.historyIndex >= state.history.length - 1;
}

function pushHistory(view) {
  state.history = state.history.slice(0, state.historyIndex + 1);
  const last = state.history[state.historyIndex];
  const same = last && last.type === view.type
    && last.host === view.host && last.path === view.path && last.query === view.query;
  if (!same) {
    state.history.push(view);
    state.historyIndex = state.history.length - 1;
  }
  updateHistoryButtons();
}

function cancelModeReload() {
  if (state.modeReloadTimer) {
    clearTimeout(state.modeReloadTimer);
    state.modeReloadTimer = null;
  }
}

function scheduleModeReload() {
  cancelModeReload();
  if (!state.currentView) return;
  state.modeReloadTimer = setTimeout(() => {
    state.modeReloadTimer = null;
    if (state.currentView) replayView(state.currentView);
  }, 200);
}

/* ---------- Telemetry & Live Carriage Status ---------- */
async function getTelemetry() {
  const r = await fetch('/api/telemetry', { cache: 'no-store' });
  const data = await r.json();
  if (typeof data.delay_us === 'number' && data.delay_us !== state.delayUs) {
    state.delayUs = data.delay_us;
    updateDelayDisplay();
  }
  if (typeof data.link_up === 'boolean' && state.linkUp !== data.link_up) {
    state.linkUp = data.link_up;
    updateLinkUI();
  }
  return data;
}

async function getCarriageStatus() {
  const r = await fetch('/api/carriage/status', { cache: 'no-store' });
  return await r.json();
}

function renderCarriageStatus(st) {
  if (!st || !st.ok) return;
  state.carriageStatus = st;
  if (typeof st.link_up === 'boolean' && state.linkUp !== st.link_up) {
    state.linkUp = st.link_up;
    updateLinkUI();
  }

  const docSt = st.mars_doc_status || {};
  const q = st.relay_queue_for_mars || { items: 0, bytes: 0 };
  const marsItems = st.nodes?.mars?.vault_items_count ?? 0;
  if (docSt.status === 'hit' && docSt.allowed) state.everDelivered = true;

  let marsLabel = `Empty (${marsItems} items — 404 miss)`;
  let navTagText = 'Empty';
  let navTagCls = 'nav-tag';
  if (docSt.status === 'hit' && docSt.allowed) {
    marsLabel = `Available offline (v${docSt.version}, ${st.publisher_id})`;
    navTagText = q.items > 0 ? `v${docSt.version} · Q:${q.items}` : `Live v${docSt.version}`;
    navTagCls = q.items > 0 ? 'nav-tag queued' : 'nav-tag live';
  } else if (docSt.status === 'revoked') {
    marsLabel = `Revoked (withdrawal received, rev seq ${st.mars_max_rev_seq}, 410 — send a new signed version to restore)`;
    navTagText = 'Revoked';
    navTagCls = 'nav-tag revoked';
  } else if (docSt.status === 'expired') {
    marsLabel = `Expired (v${docSt.version || st.mars_max_version} past freshness lifetime, 410 — send a new signed copy to renew)`;
    navTagText = 'Expired';
    navTagCls = 'nav-tag revoked';
  } else if (docSt.status === 'uncertain_clock') {
    marsLabel = 'Clock uncertain (cannot prove copy is still fresh, 410)';
    navTagText = 'Clock?';
    navTagCls = 'nav-tag queued';
  } else if (q.items > 0) {
    marsLabel = `Empty on Mars (${q.items} item queued on Relay)`;
    navTagText = `Queued (${q.items})`;
    navTagCls = 'nav-tag queued';
  }

  setText('carriage-mars-state', marsLabel);
  setText('carriage-earth-relay', `v${st.earth_max_version} · rev ${st.relay_max_rev_seq} · ${fmtBytes(st.earth_to_relay_bytes)}`);
  setText(
    'carriage-relay-queue',
    q.items > 0
      ? `${q.items} item${q.items === 1 ? '' : 's'} (${fmtBytes(q.bytes)}) — ${state.linkUp ? 'awaiting acknowledgment' : 'waiting for reconnect'}`
      : '0 items (0 B)',
  );
  setText('carriage-relay-mars', `v${st.mars_max_version} · rev ${st.mars_max_rev_seq} · ${fmtBytes(st.relay_to_mars_bytes)}`);
  setText('carriage-total-bytes', `${fmtBytes(st.total_carriage_bytes)} (separate from browser proxy)`);
  setText('carriage-publisher', `${st.publisher_id} (${st.publisher_key_fp})`);
  setText(
    'inspect-carriage-bytes',
    `${fmtBytes(st.earth_to_relay_bytes)} / ${fmtBytes(st.relay_to_mars_bytes)}${q.items > 0 ? ` (queued ${q.items})` : ''}`,
  );

  const navBadge = $('nav-live-badge');
  if (navBadge) {
    navBadge.textContent = navTagText;
    navBadge.className = navTagCls;
  }
  setText('replica-badge', q.items > 0 ? String(q.items) : '');
  const revokeBtn = $('btn-carriage-revoke');
  if (revokeBtn) revokeBtn.disabled = !st.last_bundle_id || Boolean(st.last_bundle_revoked);
  updatePathStrip();
  updateNavAvailability();
  evaluateTour();
}

let carriageStatusSeq = 0;

async function refreshCarriageStatus() {
  const seq = ++carriageStatusSeq;
  try {
    const st = await getCarriageStatus();
    if (seq !== carriageStatusSeq) return st;
    renderCarriageStatus(st);
    return st;
  } catch (_) {
    return null;
  }
}

async function deliverLiveReplica() {
  const btn = $('btn-carriage-deliver');
  if (btn) btn.disabled = true;
  try {
    const { resp, data } = await postJson('/api/carriage/deliver', {});
    if (data.status) {
      ++carriageStatusSeq;
      renderCarriageStatus(data.status);
    } else await refreshCarriageStatus();
    if (data.ok) {
      const dest = data.delivered_to_mars ? 'Earth → Relay → Mars mTLS' : 'queued on Relay while Mars offline';
      logEvent(`Live carriage ${data.bundle_id} (${fmtBytes(data.payload_bytes)} signed; ${dest})`);
      if (data.delivered_to_mars) state.everDelivered = true;
      showToast(data.delivered_to_mars
        ? 'Signed copy delivered to Mars — it can now be read offline at 0 B over the Earth link.'
        : 'Signed copy queued at the Relay. Reconnect the Earth link to deliver it to Mars.');
      evaluateTour();
    } else {
      logEvent(`Live carriage deliver rejected: ${data.error || data.message || resp.status}`);
      showToast(`Could not deliver the signed copy: ${data.error || data.message || resp.status}`);
    }
    return data;
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function revokeLiveReplica(reason = 'errata_withdrawal_while_disconnected') {
  const btn = $('btn-carriage-revoke');
  if (btn) btn.disabled = true;
  try {
    const { resp, data } = await postJson('/api/carriage/revoke', { reason });
    if (data.status) {
      ++carriageStatusSeq;
      renderCarriageStatus(data.status);
    } else await refreshCarriageStatus();
    if (data.ok) {
      const dest = data.delivered_to_mars ? 'applied on Mars' : 'queued on Relay while Mars offline';
      logEvent(`Issuer signed revocation ${data.revocation_id} (${fmtBytes(data.payload_bytes)}; ${dest})`);
      showToast(data.delivered_to_mars
        ? 'Signed revocation applied on Mars — the copy is withdrawn (410).'
        : 'Signed revocation is waiting at the Relay. Reconnect the Earth link to apply it on Mars.');
      evaluateTour();
    } else {
      logEvent(`Revocation skipped: ${data.message || data.error || resp.status}`);
    }
    return data;
  } finally {
    if (state.carriageStatus) renderCarriageStatus(state.carriageStatus);
  }
}

let linkTransition = Promise.resolve();

async function setLinkState(up, { announce = true } = {}) {
  const run = async () => {
    const { data } = await postJson('/api/link', { up });
    state.linkUp = Boolean(data.link_up);
    updateLinkUI();
    if (data.carriage) {
      ++carriageStatusSeq;
      renderCarriageStatus(data.carriage);
    } else await refreshCarriageStatus();
    logEvent(`Relay link -> ${state.linkUp ? 'ONLINE' : 'OUTAGE'}`);
    if (announce) {
      showToast(state.linkUp
        ? 'Earth link restored — queued retractions and deliveries can now reach Mars.'
        : 'Earth link cut. Local Mars sites, cached pages, and saved archives can still open.');
    }
    evaluateTour();
    return state.linkUp;
  };
  linkTransition = linkTransition.then(run, run);
  return linkTransition;
}

async function toggleLink() {
  return setLinkState(!state.linkUp);
}

async function ensureLink(up, opts = {}) {
  if (state.linkUp === up) return state.linkUp;
  return setLinkState(up, opts);
}

/* ---------- Guided Tour & Scenarios ---------- */
const {
  loadTour,
  evaluateTour,
  setTourCollapsed,
  setTourVisible,
  resetTour,
  runTourAction,
  runScenario,
} = createTour({
  state,
  $,
  setText,
  showToast,
  ensureLink,
  setLinkState,
  applyMode,
  updateModeButtons,
  navigate,
  refreshCarriageStatus,
  deliverLiveReplica,
  revokeLiveReplica,
});

/* ---------- Provenance Ribbon, Drawers & Navigation Chrome ---------- */
function setConfirmationPill(status, detail) {
  const el = $('inspect-confirmation');
  if (!el) return;
  const wrap = $('confirm-wrap');
  if (wrap) wrap.hidden = false;
  const cls = status === 'confirmed' ? 'confirmed'
    : status === 'uncertain' ? 'uncertain'
      : (status === 'conflict' || status === 'rejected') ? 'conflict'
        : status === 'in_flight' ? 'live' : 'idle';
  el.textContent = '';
  const pill = document.createElement('span');
  pill.className = `pill ${cls}`;
  pill.textContent = `${status}${detail ? ' · ' + detail : ''}`;
  el.appendChild(pill);
}

function updateByteDisplays({ navDelta, prefetchDelta, totalMars, totalRelay }) {
  setText('ribbon-nav-bytes', fmtBytes(navDelta));
  setText('ribbon-prefetch-bytes', fmtBytes(state.prefetchBytesTotal));
  setText('ribbon-total-bytes', fmtBytes(totalMars));
  const prefetchWrap = $('prefetch-metric-wrap');
  if (prefetchWrap) prefetchWrap.hidden = state.prefetchBytesTotal === 0;

  setText('inspect-nav-bytes', fmtBytes(navDelta));
  setText('inspect-prefetch-bytes', `${fmtBytes(prefetchDelta)} / ${fmtBytes(state.prefetchBytesTotal)}`);
  setText('inspect-bytes', `${fmtBytes(navDelta + prefetchDelta)} / ${fmtBytes(totalMars)}`);
  setText('inspect-relay-bytes', fmtBytes(totalRelay));
  setText('inspect-prefetch', String(state.prefetchedUrls.size));
}

const {updatePathStrip, help, hideHelp, updateHint} = connectNetwork({
  state, $, setText, sourcePillClass, updateLinkUI,
});

function updateProvenanceDisplays({ source, age, elapsed, archiveKind = '—' }) {
  state.lastSource = source;
  const outcome = outcomes[source];
  setText('inspect-outcome', outcome?.label || 'Latest response');
  setText('inspect-explanation', outcome?.explanation || 'See the source and response details below.');
  const pill = $('ribbon-source');
  if (pill) {
    pill.className = `pill ${sourcePillClass(source)}`;
    pill.textContent = outcome?.label || source;
  }
  setText('inspect-source', source);
  setText('inspect-archive-kind', archiveKind);
  setText('inspect-age', age);
  setText('inspect-elapsed', `${elapsed} ms`);
  updatePathStrip();
}

function setWhatHappened(text, tone = 'info') {
  const el = $('what-happened');
  if (!el) return;
  el.textContent = text || '';
  el.className = text ? 'what-happened visible' : 'what-happened';
  el.dataset.tone = tone;
}

function closeToolsMenu() {
  const menu = $('tools-menu');
  const btn = $('btn-tools');
  if (menu) menu.hidden = true;
  if (btn) btn.setAttribute('aria-expanded', 'false');
}

function toggleToolsMenu(force) {
  const menu = $('tools-menu');
  const btn = $('btn-tools');
  if (!menu || !btn) return;
  const open = typeof force === 'boolean' ? force : menu.hidden;
  menu.hidden = !open;
  btn.setAttribute('aria-expanded', String(open));
  if (open) closeMobileNav();
}

function openDrawer(tab) {
  if (!state.activeDrawer) {
    state.lastFocusedTrigger = document.activeElement.closest('.tools-wrap') ? $('btn-tools') : document.activeElement;
  }
  state.activeDrawer = tab;
  closeToolsMenu();
  const drawer = $('context-drawer');
  if (!drawer) return;
  drawer.classList.add('open');
  drawer.setAttribute('aria-hidden', 'false');
  $('drawer-backdrop').classList.add('open');
  closeMobileNav();

  document.querySelectorAll('.drawer-trigger').forEach((btn) => {
    const active = btn.dataset.drawer === tab;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-expanded', String(active));
  });
  document.querySelectorAll('.drawer-tabs button').forEach((t) => {
    const active = t.dataset.drawer === tab;
    t.classList.toggle('active', active);
    t.setAttribute('aria-selected', String(active));
    t.tabIndex = active ? 0 : -1;
  });
  document.querySelectorAll('.drawer-panel').forEach((p) => {
    p.classList.toggle('active', p.id === `panel-${tab}`);
  });
  drawer.querySelector('.drawer-body').scrollTop = 0;
  $('tab-' + tab).focus();
}

function closeDrawer() {
  const drawer = $('context-drawer');
  if (!drawer || !drawer.classList.contains('open')) {
    state.activeDrawer = null;
    return;
  }
  state.activeDrawer = null;
  drawer.classList.remove('open');
  drawer.setAttribute('aria-hidden', 'true');
  if (!$('nav-rail')?.classList.contains('open')) $('drawer-backdrop').classList.remove('open');
  document.querySelectorAll('.drawer-trigger').forEach((btn) => {
    btn.classList.remove('active');
    btn.setAttribute('aria-expanded', 'false');
  });
  const target = state.lastFocusedTrigger;
  if (target && typeof target.focus === 'function' && document.contains(target)) {
    target.focus();
  }
}

function drawerFocusable() {
  const drawer = state.activeDrawer ? $('context-drawer') : $('nav-rail');
  if (!drawer) return [];
  return Array.from(drawer.querySelectorAll('button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])'))
    .filter((el) => !el.disabled && el.tabIndex >= 0 && el.offsetParent !== null);
}

function toggleMobileNav(force) {
  const rail = $('nav-rail');
  if (!rail) return;
  const open = typeof force === 'boolean' ? force : !rail.classList.contains('open');
  rail.classList.toggle('open', open);
  $('btn-nav-toggle')?.setAttribute('aria-expanded', String(open));
  if (open) {
    cancelModeReload();
    closeDrawer();
    closeToolsMenu();
    $('drawer-backdrop').classList.add('open');
    $('search-input').focus();
  } else if (!state.activeDrawer) {
    $('drawer-backdrop').classList.remove('open');
  }
}

function closeMobileNav() {
  const rail = $('nav-rail');
  if (!rail) return;
  if (rail.contains(document.activeElement)) $('btn-nav-toggle').focus();
  rail.classList.remove('open');
  $('btn-nav-toggle')?.setAttribute('aria-expanded', 'false');
  if (!state.activeDrawer) $('drawer-backdrop')?.classList.remove('open');
}

function updateModeButtons() {
  document.querySelectorAll('.mode-switch button').forEach((btn) => {
    const active = btn.dataset.mode === state.mode;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-pressed', String(active));
  });
  const showPrefetch = state.mode === 'predict';
  const wrap = $('opt-predict-wrap');
  const pred = $('opt-predict');
  if (wrap) wrap.hidden = !showPrefetch;
  if (pred) pred.disabled = !showPrefetch;
  wrap?.classList.toggle('disabled', !showPrefetch);
  updateNavAvailability();
  updateHomeHint();
}

function applyMode(mode, { autoReplay = true, log = true } = {}) {
  if (!MODE_NAMES[mode]) return;
  const previous = state.mode;
  state.mode = mode;
  updateModeButtons();
  if (log) logEvent(`Switched delivery mode -> ${state.mode}`);
  if (autoReplay && previous !== mode) {
    if (pendingView) {
      if (pendingView.type === 'search') runSearch(pendingView.query);
      else navigate(pendingView.host, pendingView.path);
    } else if (state.currentView) scheduleModeReload();
  }
  evaluateTour();
}

function updateHomeHint() {
  if (!$('btn-start-tour')) return;
  const hints = {
    gateway: 'Live requests go through the relay to Earth.',
    predict: 'Cache reuses pages saved in this browser.',
    archive: 'Archive opens signed copies stored on Mars.',
  };
  setWhatHappened(state.linkUp ? hints[state.mode] : 'Earth is offline. Try Archive or the Mars Local Board.',
    state.linkUp ? 'info' : 'warn');
}

function updateLinkUI() {
  if (help.matches(':popover-open')) updateHint();
  updateHomeHint();
  const btn = $('btn-link-toggle');
  if (!btn) return;
  btn.classList.toggle('up', state.linkUp);
  btn.classList.toggle('down', !state.linkUp);
  btn.setAttribute('aria-pressed', String(state.linkUp));
  btn.setAttribute('aria-label', state.linkUp ? 'Earth online. Disconnect Earth' : 'Earth offline. Reconnect Earth');
  setText('link-label', state.linkUp ? 'Online' : 'Offline');
  setText('link-action', state.linkUp ? 'Disconnect' : 'Reconnect');
  btn.title = state.linkUp ? 'Cut the simulated Earth link between Mars and Relay' : 'Reconnect the simulated Earth link between Mars and Relay';
  updatePathStrip();
  updateNavAvailability();
}

function highlightActiveNav(host, path) {
  const clean = safeLogPath(path);
  state.activeRoute = `${host}${clean}`;
  document.querySelectorAll('.nav-btn').forEach((btn) => {
    const match = btn.dataset.host === host && btn.dataset.path === clean;
    btn.classList.toggle('active', match);
    btn.setAttribute('aria-current', match ? 'page' : 'false');
  });
}

function clearActiveNav() {
  state.activeRoute = null;
  document.querySelectorAll('.nav-btn').forEach((btn) => {
    btn.classList.remove('active');
    btn.setAttribute('aria-current', 'false');
  });
}

function availabilityFor(host, path) {
  if (host === 'mars.test') return ['Local', 'ok'];
  if (host === 'earth-only.test') return ['Blocked', 'bad'];
  if (host === 'global.test') return state.linkUp ? ['Online only', 'warn'] : ['Needs Earth', 'bad'];
  if (host === 'earth.test' && (path === '/nonce' || path === '/private-feed')) {
    return state.linkUp ? ['Live only', 'warn'] : ['Offline', 'bad'];
  }
  if (host === 'earth.test' && path === '/checkout') {
    return state.linkUp ? ['', ''] : ['Offline', 'bad'];
  }
  if (host === 'earth.test' && path.startsWith('/docs/')) {
    if (state.mode === 'archive') {
      if (path === '/docs/orbital-relay') return ['', ''];
      return ['Saved', 'ok'];
    }
    if (state.mode === 'predict') {
      const url = `https://earth.test${path}`;
      if (state.prefetchedUrls.has(url)) return ['Prefetched', 'ok'];
      if (state.cachedUrls.has(url)) return ['Cached', 'ok'];
      return state.linkUp ? ['', ''] : ['Offline', 'bad'];
    }
    return state.linkUp ? ['', ''] : ['Offline', 'bad'];
  }
  return ['', ''];
}

function updateNavAvailability() {
  document.querySelectorAll('.nav-btn').forEach((btn) => {
    const replica = btn.querySelector('#nav-live-badge');
    if (replica) replica.hidden = state.mode !== 'archive';
    const tag = btn.querySelector('.nav-avail');
    if (!tag) return;
    const host = btn.dataset.host || '';
    const path = btn.dataset.path || '';
    const [label, cls] = availabilityFor(host, path);
    tag.textContent = label;
    tag.className = `nav-avail ${cls}`.trim();
    tag.title = label ? `${label} in the current mode` : '';
  });
}

function updatePrefetchMarkers(container) {
  if (!container) return;
  const root = container.querySelector('#doc-viewport') || container;
  root.querySelectorAll('a[data-prefetch="safe"]').forEach((a) => {
    const href = a.getAttribute('href') || '';
    if (!href.startsWith('/')) return;
    const url = `https://earth.test${href}`;
    const prefetched = state.prefetchedUrls.has(url);
    a.classList.toggle('is-prefetched', prefetched);
    a.title = prefetched
      ? 'Prefetched into your browser cache — opens offline at 0 B'
      : 'Safe public link — eligible for background prefetch in Cache mode';
  });
}

/* ---------- Endpoint Prediction & Navigation ---------- */
async function runEndpointPrediction(container, host, token) {
  if (state.mode !== 'predict' || !state.predictEnabled || host !== 'earth.test') {
    state.lastPrefetchBytes = 0;
    return { count: 0, prefetchDeltaBytes: 0, totalMars: null, totalRelay: null };
  }
  const links = Array.from(container.querySelectorAll('a[data-prefetch="safe"]'));
  const before = await getTelemetry();
  let count = 0;
  for (const a of links) {
    if (token !== state.loadingToken || !state.predictEnabled || !state.linkUp) break;
    const href = a.getAttribute('href') || '';
    if (!href.startsWith('/docs/')) continue;
    const url = `https://earth.test${href}`;
    if (state.prefetchedUrls.has(url)) continue;
    try {
      const r = await fetch(url, { cache: 'default' });
      if (r.ok) {
        await r.text();
        state.prefetchedUrls.add(url);
        if (!state.cachedUrls.has(url)) state.prefetchedOnlyUrls.add(url);
        count += 1;
        logEvent(`Prefetched safe public link: ${href}`);
      }
    } catch (_) {
      // Do not claim prefetch succeeded when link fails
    }
  }
  const after = await getTelemetry();
  const prefetchDeltaBytes = Math.max(0, after.mars_bytes - before.mars_bytes);
  state.lastPrefetchBytes = prefetchDeltaBytes;
  state.prefetchBytesTotal += prefetchDeltaBytes;
  if (count > 0 || prefetchDeltaBytes > 0) {
    logEvent(`Endpoint prediction batch: ${count} links (${fmtBytes(prefetchDeltaBytes)})`);
  }
  updatePrefetchMarkers(container);
  updateNavAvailability();
  evaluateTour();
  return { count, prefetchDeltaBytes, totalMars: after.mars_bytes, totalRelay: after.relay_bytes };
}

function recordEvidence(source, { ok, host, path, mode }) {
  if (source === 'live-origin (via relay)') state.everLive = true;
  if (source === 'browser-http-cache' || source === 'endpoint-prediction-cache') state.everCache = true;
  if (source === 'live-carriage-replica (mTLS)') state.everDelivered = true;
  if (source === 'live-carriage-revoked (410)') state.everRevoked = true;
  if (!state.linkUp && ok && (
    source === 'browser-http-cache'
    || source === 'endpoint-prediction-cache'
    || source === 'live-carriage-replica (mTLS)'
    || source.startsWith('authorized-labeled-archive')
  )) {
    state.everOfflineRead = true;
  }
}

function classifyResponse({ resp, url, host, isArchive, navDeltaBytes, banner, cacheMode }) {
  if (host === 'mars.test') {
    return { source: 'mars-local-service', age: 'Local authority · 0s', archiveKindLabel: '—' };
  }
  if (isArchive) {
    const isLiveCarriage = (resp.headers.get('X-Nearnet-Archive-Kind') || 'seeded_fixture') === 'live_carriage';
    if (resp.ok) {
      const ageS = resp.headers.get('X-Nearnet-Age') || '0';
      const remS = resp.headers.get('X-Nearnet-Expires-In') || '?';
      const pub = resp.headers.get('X-Nearnet-Publisher') || '?';
      const bdl = resp.headers.get('X-Nearnet-Bundle') || '?';
      const age = `Age ${ageS}s · ${remS}s valid`;
      if (isLiveCarriage) {
        const carriageBytes = resp.headers.get('X-Nearnet-Carriage-Bytes') || '0';
        const pubId = String(pub).split(' ')[0];
        banner.textContent = `Signed copy from Earth · Publisher ${pubId} · Bundle ${bdl} · Age ${ageS}s · Valid ${remS}s · Transfer ${fmtBytes(carriageBytes)} · 0 B browser read`;
        banner.classList.add('visible', 'live-replica');
        return { source: 'live-carriage-replica (mTLS)', age, archiveKindLabel: 'Signed copy delivered from Earth' };
      }
      const seededPub = String(pub).split(' ')[0];
      banner.textContent = `Preloaded archive · Signed copy · Publisher ${seededPub} · Bundle ${bdl} · Age ${ageS}s · Valid ${remS}s · 0 B link`;
      banner.classList.add('visible');
      return { source: 'authorized-labeled-archive (vault)', age, archiveKindLabel: 'Preloaded archive' };
    }
    const rawStatusHeader = (resp.headers.get('X-Nearnet-Status') || '').trim();
    const rawSourceHeader = (resp.headers.get('X-Nearnet-Source') || '').trim();
    const vaultStatus = rawStatusHeader || rawSourceHeader.replace(/^(live-carriage|archive)-/, '');
    const reason = resp.headers.get('X-Nearnet-Reason') || '';
    if (isLiveCarriage) {
      const kindLabel = 'Signed copy delivered from Earth';
      if (resp.status === 410) {
        if (vaultStatus === 'expired') {
          banner.textContent = 'Expired on Mars (410) · Signed copy passed its freshness lifetime — send a new signed copy from Earth to renew it.';
          banner.classList.add('visible', 'revoked');
          return { source: 'live-carriage-expired (410)', age: 'Expired on Mars', archiveKindLabel: kindLabel };
        }
        if (vaultStatus === 'uncertain_clock') {
          banner.textContent = 'Clock uncertainty exceeds remaining lifetime (410) · Mars refuses to serve a copy that may already be expired.';
          banner.classList.add('visible', 'revoked');
          return { source: 'live-carriage-uncertain-clock (410)', age: 'Clock uncertain', archiveKindLabel: kindLabel };
        }
        banner.textContent = `Revoked by publisher (410) · Signed retraction via Earth → Relay → Mars mTLS${reason ? ' · ' + reason : ''}`;
        banner.classList.add('visible', 'revoked');
        return { source: 'live-carriage-revoked (410)', age: 'Revoked on Mars', archiveKindLabel: kindLabel };
      }
      if (resp.status === 404) {
        banner.textContent = 'No copy on Mars (404) — deliver a signed copy from Earth to read it offline.';
        banner.classList.add('visible', 'revoked');
        return { source: 'live-carriage-empty (404)', age: 'Mars store empty', archiveKindLabel: kindLabel };
      }
      return { source: `live-carriage-denied (${resp.status})`, age: 'Unavailable', archiveKindLabel: kindLabel };
    }
    if (resp.status === 410) {
      if (vaultStatus === 'expired') {
        banner.textContent = 'Preloaded archive · Expired on Mars (410) · Stored copy passed its freshness lifetime.';
        banner.classList.add('visible', 'revoked');
        return { source: 'archive-expired (410)', age: 'Expired on Mars', archiveKindLabel: 'Preloaded archive' };
      }
      if (vaultStatus === 'uncertain_clock') {
        banner.textContent = 'Preloaded archive · Clock uncertainty exceeds remaining lifetime (410).';
        banner.classList.add('visible', 'revoked');
        return { source: 'archive-uncertain-clock (410)', age: 'Clock uncertain', archiveKindLabel: 'Preloaded archive' };
      }
      banner.textContent = `Preloaded archive · Revoked by publisher (410)${reason ? ' · ' + reason : ''}`;
      banner.classList.add('visible', 'revoked');
      return { source: 'archive-revoked (410)', age: 'Revoked on Mars', archiveKindLabel: 'Preloaded archive' };
    }
    return { source: `archive-denied (${resp.status})`, age: 'Unavailable', archiveKindLabel: 'Preloaded archive' };
  }
  if (!resp.ok) return { source: `origin-error (${resp.status})`, age: '—', archiveKindLabel: '—' };
  if (navDeltaBytes === 0) {
    if (state.prefetchedOnlyUrls.has(url)) {
      state.prefetchedOnlyUrls.delete(url);
      state.cachedUrls.add(url);
      return { source: 'endpoint-prediction-cache', age: 'Prefetched · 0 B nav', archiveKindLabel: '—' };
    }
    state.cachedUrls.add(url);
    return { source: 'browser-http-cache', age: 'Cached · 0 B nav', archiveKindLabel: '—' };
  }
  if (cacheMode === 'default' && !/no-store/i.test(resp.headers.get('Cache-Control') || '')) {
    state.cachedUrls.add(url);
  }
  state.prefetchedOnlyUrls.delete(url);
  return { source: 'live-origin (via relay)', age: 'Fresh from origin', archiveKindLabel: '—' };
}

function makeButton(label, className, onClick) {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = className;
  btn.textContent = label;
  btn.addEventListener('click', onClick);
  return btn;
}

function renderErrorView(viewport, source, statusCode, bodyText, { host, path, isArchive } = {}) {
  viewport.textContent = '';
  const wrap = document.createElement('div');
  wrap.className = 'error-page';
  const h1 = document.createElement('h1');
  const pre = document.createElement('pre');
  pre.className = 'error-detail';
  pre.textContent = bodyText;
  const actions = document.createElement('div');
  actions.className = 'error-actions';

  if (source === 'live-carriage-empty (404)') {
    h1.textContent = 'Not Yet Delivered to Mars (404)';
    const p = document.createElement('p');
    p.textContent = 'This story belongs to the live signed carriage store, which starts empty on Mars. Deliver a signed copy from Earth through Relay so it can be read offline at 0 B over the link.';
    const deliverBtn = makeButton('Send Signed Copy to Mars', 'btn primary', async () => {
      deliverBtn.disabled = true;
      deliverBtn.textContent = 'Sending signed copy…';
      const res = await deliverLiveReplica();
      deliverBtn.disabled = false;
      deliverBtn.textContent = 'Send Signed Copy to Mars';
      if (res.ok && res.delivered_to_mars) await navigate('earth.test', '/docs/orbital-relay');
    });
    const openReplica = makeButton('Open Replica Controls', 'btn', () => openDrawer('replica'));
    actions.append(deliverBtn, openReplica);
    wrap.append(h1, p, actions, pre);
  } else if (source === 'live-carriage-revoked (410)') {
    h1.textContent = 'Replica Withdrawn by Publisher (410 Revoked)';
    const p = document.createElement('p');
    p.textContent = 'Mars received a signed Ed25519 revocation from Earth through Relay over pinned mTLS and redacted the stored replica. Sending a new signed version from Earth can restore access in the same session.';
    const reissueBtn = makeButton('Send Signed Copy to Mars', 'btn primary', async () => {
      reissueBtn.disabled = true;
      reissueBtn.textContent = 'Sending new signed version…';
      const res = await deliverLiveReplica();
      reissueBtn.disabled = false;
      reissueBtn.textContent = 'Send Signed Copy to Mars';
      if (res.ok && res.delivered_to_mars) await navigate('earth.test', '/docs/orbital-relay');
    });
    actions.append(
      reissueBtn,
      makeButton('Open Mars Encyclopedia', 'btn', () => navigate('earth.test', '/docs/index')),
      makeButton('Open Replica Controls', 'btn', () => openDrawer('replica')),
    );
    wrap.append(h1, p, actions, pre);
  } else if (source === 'live-carriage-expired (410)') {
    h1.textContent = 'Signed Copy Expired on Mars (410 Expired)';
    const p = document.createElement('p');
    p.textContent = 'The signed copy on Mars passed its freshness lifetime and was not withdrawn by the publisher. Mars refuses to serve stale copies offline; send a fresh signed copy from Earth to renew it.';
    const renewBtn = makeButton('Send Signed Copy to Mars', 'btn primary', async () => {
      renewBtn.disabled = true;
      renewBtn.textContent = 'Sending fresh copy…';
      const res = await deliverLiveReplica();
      renewBtn.disabled = false;
      renewBtn.textContent = 'Send Signed Copy to Mars';
      if (res.ok && res.delivered_to_mars) await navigate('earth.test', '/docs/orbital-relay');
    });
    actions.append(
      renewBtn,
      makeButton('Open Replica Controls', 'btn', () => openDrawer('replica')),
    );
    wrap.append(h1, p, actions, pre);
  } else if (source === 'live-carriage-uncertain-clock (410)' || source === 'archive-uncertain-clock (410)') {
    h1.textContent = 'Clock Uncertainty Exceeds Freshness Window (410)';
    const p = document.createElement('p');
    p.textContent = 'Mars cannot prove that this stored copy is still within its freshness lifetime given the current clock uncertainty margin, so it refuses to serve it.';
    actions.append(makeButton('Open Mars Encyclopedia', 'btn', () => navigate('earth.test', '/docs/index')));
    wrap.append(h1, p, actions, pre);
  } else if (source === 'archive-expired (410)') {
    h1.textContent = 'Preloaded Archive Copy Expired (410 Expired)';
    const p = document.createElement('p');
    p.textContent = 'This preloaded archive copy passed its freshness lifetime. Switch to Live or Cache mode while Earth is online to fetch a fresh copy.';
    wrap.append(h1, p, pre);
  } else if (source === 'archive-revoked (410)') {
    h1.textContent = 'Preloaded Archive Copy Revoked (410 Revoked)';
    const p = document.createElement('p');
    p.textContent = 'The publisher issued a signed revocation for this preloaded archive copy.';
    wrap.append(h1, p, pre);
  } else if (source === 'blocked-acl (403)') {
    h1.textContent = 'Access Denied at the Mars Gateway';
    const p = document.createElement('p');
    p.textContent = 'The Mars gateway rules forbid reaching this site from Mars (HTTP 403). Reach permission is separate from store permission: Mars cannot contact this origin at all.';
    actions.append(makeButton('Mars Local Board (always on)', 'btn', () => navigate('mars.test', '/status')));
    wrap.append(h1, p, actions, pre);
  } else {
    h1.textContent = `Request Denied (${statusCode})`;
    const p = document.createElement('p');
    p.textContent = `The request for https://${host || 'earth.test'}${safeLogPath(path || '/')} was not successful.`;
    wrap.append(h1, p, pre);
  }
  viewport.appendChild(wrap);
}

function renderOfflineFallback(viewport, host, path, source, err) {
  viewport.textContent = '';
  const wrap = document.createElement('div');
  wrap.className = 'offline-page';
  const h1 = document.createElement('h1');
  const p = document.createElement('p');
  const actions = document.createElement('div');
  actions.className = 'offline-actions';

  if (source === 'blocked-acl (403)' || host === 'earth-only.test') {
    h1.textContent = 'Access Denied at the Mars Gateway';
    p.textContent = 'Mars is not allowed to reach this site (HTTP 403). The Mars gateway blocks the request before it crosses the link.';
    actions.append(
      makeButton('Mars Local Board (always on)', 'btn', () => navigate('mars.test', '/status')),
      makeButton('Open Mars Encyclopedia in Archive', 'btn', () => {
        applyMode('archive', { autoReplay: false });
        navigate('earth.test', '/docs/index');
      }),
    );
    wrap.append(h1, p, actions);
  } else {
    h1.textContent = 'Earth Link Unavailable';
    p.textContent = state.linkUp
      ? `Could not reach https://${host}${safeLogPath(path)}. The origin did not answer through Relay.`
      : `The Earth link is offline, so https://${host}${safeLogPath(path)} could not be fetched from Earth. Pages already saved, cached, or hosted on Mars can still open.`;
    const list = document.createElement('div');
    list.className = 'offline-list';
    list.append(
      makeButton('Mars Local Board — served on Mars (0 B)', 'offline-link', () => navigate('mars.test', '/status')),
      makeButton('Mars Encyclopedia — preloaded Archive copy (0 B)', 'offline-link', () => {
        applyMode('archive', { autoReplay: false });
        navigate('earth.test', '/docs/index');
      }),
    );
    const cached = [];
    state.prefetchedUrls.forEach((url) => {
      const m = url.match(/^https:\/\/earth\.test(\/docs\/.*)$/);
      if (m) cached.push(m[1]);
    });
    state.cachedUrls.forEach((url) => {
      const m = url.match(/^https:\/\/earth\.test(\/docs\/.*)$/);
      if (m && !cached.includes(m[1])) cached.push(m[1]);
    });
    cached.slice(0, 4).forEach((docPath) => {
      list.append(makeButton(`Cached on Mars: ${docPath}`, 'offline-link', () => {
        applyMode('predict', { autoReplay: false });
        navigate('earth.test', docPath);
      }));
    });
    logEvent('Browser error: ' + String(err));
    const actions2 = document.createElement('div');
    actions2.className = 'error-actions';
    actions2.append(
      makeButton('Retry with Earth link restored', 'btn primary', async () => {
        await ensureLink(true, { announce: false });
        navigate(host, path);
      }),
      makeButton('Browse sites', 'btn', () => {
        toggleMobileNav(true);
      }),
    );
    wrap.append(h1, p, list, actions2);
  }
  viewport.appendChild(wrap);
  return wrap;
}

function renderCheckoutExplainer(el, result) {
  if (!el) return;
  const normalized = normalizeCheckoutResult(result);
  const status = normalized?.status || 'idle';
  el.dataset.status = status;
  el.textContent = '';
  if (status === 'uncertain') {
    el.textContent = `Confirmation lost for ${normalized.action_id || 'your order'}. Earth may have saved it, so Mars marked it Uncertain. Click Reconcile Pending before submitting again.`;
  } else if (status === 'confirmed') {
    const dedup = normalized.deduplicated ? ' (deduplicated — Earth already had this order ID)' : '';
    const revision = normalized.revision ?? '?';
    el.textContent = `Confirmed by Earth: ${normalized.action_id || 'order'} saved${dedup}. Revision ${revision}.`;
  } else if (status === 'conflict') {
    el.textContent = `Conflict for ${normalized.action_id || 'order'}: the expected revision did not match Earth's current revision. Reconcile pending actions before retrying.`;
  } else if (status === 'rejected') {
    el.textContent = `Rejected before sending: ${normalized.action_id || 'order'} was not accepted by the local journal.`;
  } else {
    el.textContent = 'Ready to send through Relay.';
  }
}

function renderCheckoutView(viewport) {
  viewport.textContent = '';
  const wrap = document.createElement('div');
  wrap.className = 'checkout-page';
  const kicker = document.createElement('p');
  kicker.className = 'welcome-kicker';
  kicker.textContent = 'earth.test · simulated order page';
  const h1 = document.createElement('h1');
  h1.textContent = 'Solar Panel Checkout';
  const lead = document.createElement('p');
  lead.className = 'lead';
  lead.textContent = 'Submit a simulated order for two solar panels. If the reply gets lost, use Reconcile Pending to check whether Earth received it.';
  const box = document.createElement('div');
  box.className = 'checkout-box';
  const row = document.createElement('div');
  row.className = 'checkout-row';
  const label = document.createElement('label');
  label.htmlFor = 'checkout-note';
  label.textContent = 'Order note';
  const input = document.createElement('input');
  input.type = 'text';
  input.id = 'checkout-note';
  input.value = 'Order 2 solar panels (simulated)';
  row.append(label, input);
  const check = document.createElement('label');
  check.className = 'checkout-check';
  const chk = document.createElement('input');
  chk.type = 'checkbox';
  chk.id = 'checkout-drop-ack';
  chk.checked = true;
  const chkText = document.createElement('span');
  chkText.textContent = 'Simulate a lost confirmation after Earth saves the order';
  check.append(chk, chkText);
  const actions = document.createElement('div');
  actions.className = 'checkout-actions';
  const statusBox = document.createElement('div');
  statusBox.id = 'checkout-status';
  statusBox.className = 'checkout-status';
  statusBox.setAttribute('role', 'status');
  if (state.lastCheckoutOrderId) {
    statusBox.dataset.order = state.lastCheckoutOrderId;
  }
  const existingOrder = (state.actions || []).find(a => a.action_id === statusBox.dataset.order) || null;
  renderCheckoutExplainer(statusBox, existingOrder);
  if (statusBox.dataset.order && !existingOrder) {
    refreshActions().then((acts) => {
      const found = (acts || []).find(a => a.action_id === statusBox.dataset.order);
      if (found) renderCheckoutExplainer(statusBox, found);
    }).catch(() => {});
  }

  const submit = makeButton('Submit Order to Earth', 'btn primary', async () => {
    submit.disabled = true;
    submit.textContent = 'Sending through Relay…';
    reconcile.disabled = true;
    try {
      const result = await submitAction({
        dropAck: chk.checked,
        expectedRevision: state.currentRevision,
        note: input.value,
      });
      state.lastCheckoutOrderId = result.action_id;
      statusBox.dataset.order = result.action_id;
      renderCheckoutExplainer(statusBox, result);
    } catch {
      statusBox.textContent = 'Could not verify the order. Check the action journal before retrying.';
    } finally {
      submit.disabled = false;
      reconcile.disabled = false;
      submit.textContent = 'Submit Order to Earth';
    }
  });
  const reconcile = makeButton('Reconcile Pending', 'btn sage', async () => {
    submit.disabled = reconcile.disabled = true;
    try {
      const results = await reconcilePending();
      const order = results.find(result => result.action_id === statusBox.dataset.order);
      if (order) renderCheckoutExplainer(statusBox, order);
      else showToast(results.length ? 'Other actions checked. See the journal for results.' : 'No pending actions.');
    } catch {
      statusBox.textContent = 'Could not check the journal. Try Reconcile Pending again.';
    } finally {
      submit.disabled = reconcile.disabled = false;
    }
  });
  const openActions = makeButton('Open Action Journal', 'btn', () => openDrawer('actions'));
  actions.append(submit, reconcile, openActions);
  box.append(row, check, actions, statusBox);
  const note = document.createElement('p');
  note.className = 'checkout-note';
  note.textContent = 'Reconciliation checks the same order ID. Submitting again creates a new order.';
  wrap.append(kicker, h1, lead, box, note);
  viewport.appendChild(wrap);
}

// The proxy exposes shared counters. Take one navigation measurement at a
// time and never let a superseded result replace a newer page or Home.
let pendingView = null;
let navigationQueue = Promise.resolve();

function queueView(view, load) {
  cancelModeReload();
  $('toast').classList.remove('visible');
  pendingView = view;
  const token = ++state.loadingToken;
  const run = async () => {
    if (token !== state.loadingToken) return;
    try {
      return await load(token);
    } catch (error) {
      if (token === state.loadingToken) showToast('Could not complete the request: ' + error.message);
    } finally {
      if (token === state.loadingToken) {
        pendingView = null;
        setLoading(false);
      }
    }
  };
  navigationQueue = navigationQueue.then(run, run);
  return navigationQueue;
}

function navigate(host, path, opts = {}) {
  return queueView({ type: 'route', host, path }, token => loadPage(host, path, opts, token));
}

async function loadPage(host, path, opts, loadingToken) {
  cancelModeReload();
  closeMobileNav();
  highlightActiveNav(host, path);

  const banner = $('archive-banner');
  const viewport = $('doc-viewport');
  banner.classList.remove('visible', 'live-replica', 'revoked');
  banner.textContent = '';
  setWhatHappened('', 'info');

  const isArchive = state.mode === 'archive' && host === 'earth.test'
    && (path.startsWith('/docs/') || path.startsWith('/media/'));
  const isCheckout = host === 'earth.test' && safeLogPath(path) === '/checkout';
  setLoading(true, loadingMessageFor(host, path, isArchive));

  await waitForPendingMedia();
  const before = await getTelemetry();
  if (loadingToken !== state.loadingToken) return;
  const t0 = performance.now();
  const url = isArchive ? `https://archive.mars.test/snapshot/${host}${path}` : `https://${host}${path}`;
  const cacheMode = (isArchive || state.mode === 'gateway' || opts.reload) ? 'no-store' : 'default';
  const fetchOpts = { cache: cacheMode };

  try {
    const resp = await fetch(url, fetchOpts);
    const bodyText = await resp.text();
    const elapsed = Math.round(performance.now() - t0);
    const after = await getTelemetry();
    if (loadingToken !== state.loadingToken) return;
    const navDeltaBytes = Math.max(0, after.mars_bytes - before.mars_bytes);

    const { source, age, archiveKindLabel } = classifyResponse({
      resp, url, host, isArchive, navDeltaBytes, banner, cacheMode,
    });
    recordEvidence(source, { ok: resp.ok, host, path, mode: state.mode });
    if (resp.ok) {
      const mediaOrigin = isArchive ? `https://archive.mars.test/snapshot/${host}` : `https://${host}`;
      if (isCheckout) {
        renderCheckoutView(viewport);
      } else {
        renderInertHtml(viewport, bodyText, mediaOrigin, {pendingImages: state.pendingImages, navigate, isSafeUrl});
        updatePrefetchMarkers(viewport);
      }
    } else {
      renderErrorView(viewport, source, resp.status, bodyText, { host, path, isArchive });
    }

    updateProvenanceDisplays({ source, age, elapsed, archiveKind: archiveKindLabel });
    updateByteDisplays({ navDelta: navDeltaBytes, prefetchDelta: 0, totalMars: after.mars_bytes, totalRelay: after.relay_bytes });
    if (isArchive) refreshCarriageStatus();
    if (!banner.classList.contains('visible')) {
      setWhatHappened(describeOutcome({
        host, path, mode: state.mode, source, navDeltaBytes, elapsed, isArchive, statusCode: resp.status,
      }), sourcePillClass(source) === 'denied' ? 'bad' : sourcePillClass(source) === 'live' ? 'live' : sourcePillClass(source) === 'idle' ? 'info' : 'good');
    } else {
      setWhatHappened('', 'info');
    }
    logEvent(`${host}${safeLogPath(path)} [${state.mode}] -> ${source} (${fmtBytes(navDeltaBytes)}, ${elapsed} ms)`);

    // Images start when the rendered document enters the DOM. Keep those
    // bytes in the session meter, outside the speculative fetch interval.
    if (state.pendingImages.size) {
      setText('loading-label', 'Loading media…');
      await waitForPendingMedia();
      if (loadingToken !== state.loadingToken) return;
      const totals = await getTelemetry();
      if (loadingToken !== state.loadingToken) return;
      after.mars_bytes = totals.mars_bytes;
      after.relay_bytes = totals.relay_bytes;
      updateByteDisplays({ navDelta: navDeltaBytes, prefetchDelta: 0,
        totalMars: totals.mars_bytes, totalRelay: totals.relay_bytes });
    }
    let prefetchDeltaBytes = 0;
    let finalTotalMars = after.mars_bytes;
    let finalTotalRelay = after.relay_bytes;
    if (resp.ok && state.mode === 'predict' && state.predictEnabled && !isCheckout) {
      setText('loading-label', 'Checking safe links…');
      const pred = await runEndpointPrediction(viewport, host, loadingToken);
      if (loadingToken !== state.loadingToken) return;
      prefetchDeltaBytes = pred.prefetchDeltaBytes;
      if (pred.totalMars !== null) {
        finalTotalMars = pred.totalMars;
        finalTotalRelay = pred.totalRelay;
      }
      updateByteDisplays({
        navDelta: navDeltaBytes, prefetchDelta: prefetchDeltaBytes,
        totalMars: finalTotalMars, totalRelay: finalTotalRelay,
      });
    }

    state.lastInspect = {
      host, path: safeLogPath(path), mode: state.mode, ok: resp.ok, statusCode: resp.status,
      source, age, deltaBytes: navDeltaBytes, navDeltaBytes,
      prefetchDeltaBytes, prefetchBytesTotal: state.prefetchBytesTotal,
      totalBytes: finalTotalMars, elapsedMs: elapsed,
    };
    if (opts.recordHistory !== false) pushHistory({ type: 'route', host, path });
    state.currentView = { type: 'route', host, path };
    updateAddressBar(host, path);
    updateHistoryButtons();
    updateNavAvailability();
    evaluateTour();
    window.scrollTo(0, 0);
    return state.lastInspect;
  } catch (err) {
    const elapsed = Math.round(performance.now() - t0);
    const after = await getTelemetry().catch(() => ({ mars_bytes: before.mars_bytes, relay_bytes: before.relay_bytes }));
    if (loadingToken !== state.loadingToken) return;
    const navDeltaBytes = Math.max(0, after.mars_bytes - before.mars_bytes);
    if (cacheMode === 'default') {
      state.cachedUrls.delete(url);
      state.prefetchedUrls.delete(url);
      state.prefetchedOnlyUrls.delete(url);
    }
    const source = host === 'earth-only.test' ? 'blocked-acl (403)' : 'unreachable / outage';
    renderOfflineFallback(viewport, host, path, source, err);

    updateProvenanceDisplays({ source, age: 'Unavailable', elapsed });
    updateByteDisplays({ navDelta: navDeltaBytes, prefetchDelta: 0, totalMars: after.mars_bytes, totalRelay: after.relay_bytes });
    setWhatHappened(describeOutcome({
      host, path, mode: state.mode, source, navDeltaBytes, elapsed, isArchive, statusCode: 0,
    }), 'bad');
    state.lastInspect = {
      host, path: safeLogPath(path), mode: state.mode, ok: false, statusCode: 0,
      source, age: 'Unavailable', deltaBytes: navDeltaBytes, navDeltaBytes,
      prefetchDeltaBytes: 0, prefetchBytesTotal: state.prefetchBytesTotal,
      totalBytes: after.mars_bytes, elapsedMs: elapsed, error: String(err),
    };
    logEvent(`FAILED ${host}${safeLogPath(path)}: ${source}`);
    if (opts.recordHistory !== false) pushHistory({ type: 'route', host, path });
    state.currentView = { type: 'route', host, path };
    updateAddressBar(host, path);
    updateHistoryButtons();
    updateNavAvailability();
    evaluateTour();
    window.scrollTo(0, 0);
    return state.lastInspect;
  }
}

/* ---------- Search ---------- */
function runSearch(query, opts = {}) {
  return queueView({ type: 'search', query }, token => loadSearch(query, opts, token));
}

async function loadSearch(query, opts, loadingToken) {
  cancelModeReload();
  closeMobileNav();
  clearActiveNav();
  const banner = $('archive-banner');
  const viewport = $('doc-viewport');
  banner.classList.remove('visible', 'live-replica', 'revoked');
  setWhatHappened('', 'info');
  setLoading(true, state.mode === 'archive' ? 'Searching the Mars archive…' : 'Searching Earth live through Relay…');
  await waitForPendingMedia();
  const before = await getTelemetry();
  if (loadingToken !== state.loadingToken) return;
  const t0 = performance.now();

  const useArchive = state.mode === 'archive';
  const url = useArchive
    ? `https://archive.mars.test/search?q=${encodeURIComponent(query)}`
    : `https://earth.test/search?q=${encodeURIComponent(query)}`;

  try {
    const r = await fetch(url, { cache: 'no-store' });
    const data = await r.json();
    const elapsed = Math.round(performance.now() - t0);
    const after = await getTelemetry();
    if (loadingToken !== state.loadingToken) return;
    const deltaBytes = Math.max(0, after.mars_bytes - before.mars_bytes);
    const source = useArchive ? 'authorized-labeled-archive-search (vault)' : 'live-origin-search (via relay)';
    if (useArchive) {
      banner.textContent = `Archive search · Local Mars index (signed copies + preloaded archive, ${fmtBytes(deltaBytes)} link bytes)`;
      banner.classList.add('visible');
    }
    viewport.textContent = '';
    const wrap = document.createElement('div');
    wrap.className = 'search-page';
    const heading = document.createElement('h1');
    heading.textContent = `Search: "${query}" (${data.hits.length})`;
    wrap.appendChild(heading);

    for (const h of data.hits) {
      const box = document.createElement('div');
      box.className = 'search-hit';
      const link = document.createElement('a');
      link.textContent = h.title || h.path;
      if (isSafeUrl(h.path)) {
        link.setAttribute('href', h.path);
        link.addEventListener('click', (ev) => {
          ev.preventDefault();
          navigate('earth.test', h.path);
        });
      }
      box.appendChild(link);
      if (useArchive && h.archive_kind) {
        const tag = document.createElement('span');
        tag.className = `hit-tag ${h.archive_kind === 'live_carriage' ? 'live' : 'seeded'}`;
        tag.textContent = h.archive_kind === 'live_carriage' ? 'Signed copy delivered from Earth' : 'Preloaded archive';
        box.appendChild(tag);
      }
      const snip = document.createElement('div');
      snip.className = 'search-snippet';
      snip.textContent = h.snippet || '';
      box.appendChild(snip);
      wrap.appendChild(box);
    }
    if (!data.hits.length) {
      const empty = document.createElement('p');
      empty.textContent = useArchive
        ? 'No saved documents on Mars match this search yet.'
        : 'No live Earth documents match this search.';
      wrap.appendChild(empty);
    }
    viewport.appendChild(wrap);
    updateProvenanceDisplays({ source, age: useArchive ? 'Local Mars index' : 'Fresh from Earth', elapsed });
    updateByteDisplays({ navDelta: deltaBytes, prefetchDelta: 0, totalMars: after.mars_bytes, totalRelay: after.relay_bytes });
    setWhatHappened(describeOutcome({
      host: 'earth.test', path: '/search', mode: state.mode, source, navDeltaBytes: deltaBytes,
      elapsed, isArchive: useArchive, statusCode: 200, query,
    }), useArchive ? 'good' : 'live');
    logEvent(`Search -> ${data.hits.length} hits via ${source} (${fmtBytes(deltaBytes)})`);
    if (opts.recordHistory !== false) pushHistory({ type: 'search', query });
    state.currentView = { type: 'search', query };
    updateAddressBarForSearch(query, useArchive);
    updateHistoryButtons();
    updateNavAvailability();
    window.scrollTo(0, 0);
    return { ok: true, source, hits: data.hits, deltaBytes, elapsedMs: elapsed };
  } catch (err) {
    const after = await getTelemetry().catch(() => before);
    if (loadingToken !== state.loadingToken) return;
    const deltaBytes = Math.max(0, after.mars_bytes - before.mars_bytes);
    updateByteDisplays({ navDelta: deltaBytes, prefetchDelta: 0, totalMars: after.mars_bytes, totalRelay: after.relay_bytes });
    if (opts.recordHistory !== false) pushHistory({ type: 'search', query });
    state.currentView = { type: 'search', query };
    updateAddressBarForSearch(query, useArchive);
    viewport.textContent = '';
    const h1 = document.createElement('h1');
    h1.textContent = 'Search Unavailable';
    const p = document.createElement('p');
    p.textContent = useArchive ? 'The local archive search failed.' : 'Try Archive to search copies saved on Mars.';
    logEvent('Search failed: ' + String(err));
    viewport.append(h1, p);
    updateProvenanceDisplays({ source: 'search-offline', age: 'Unavailable', elapsed: Math.round(performance.now() - t0) });
    setWhatHappened(useArchive ? 'The local archive search failed.' : 'Search could not reach Earth. Switch to Archive to search copies saved on Mars.', 'bad');
    return { ok: false, error: String(err) };
  }
}

/* ---------- History & Home ---------- */
function showHome({ recordHistory = true } = {}) {
  state.loadingToken++;
  pendingView = null;
  cancelModeReload();
  closeMobileNav();
  clearActiveNav();
  setTourVisible(false);
  const banner = $('archive-banner');
  if (banner) {
    banner.classList.remove('visible', 'live-replica', 'revoked');
    banner.textContent = '';
  }
  const viewport = $('doc-viewport');
  if (viewport) viewport.innerHTML = LANDING_HTML;
  evaluateTour();
  setWhatHappened('', 'info');
  updateHomeHint();
  updateAddressBarHome();
  state.lastSource = 'idle';
  updatePathStrip();
  // Inspector retains the last completed request, including its byte counts.
  const pill = $('ribbon-source');
  if (pill) {
    pill.className = 'pill idle';
    pill.textContent = 'Ready';
  }
  state.currentView = null;
  if (recordHistory) pushHistory({ type: 'home' });
  updateHistoryButtons();
  updateNavAvailability();
  setLoading(false);
  window.scrollTo(0, 0);
}

function replayCurrentView() {
  cancelModeReload();
  if (!state.currentView) return Promise.resolve();
  if (state.currentView.type === 'search') return runSearch(state.currentView.query, { recordHistory: false });
  if (state.currentView.type === 'route') {
    return navigate(state.currentView.host, state.currentView.path, { recordHistory: false, reload: true });
  }
  return Promise.resolve();
}

function replayView(view) {
  if (!view || view.type === 'home') return showHome({ recordHistory: false });
  if (view.type === 'search') return runSearch(view.query, { recordHistory: false });
  return navigate(view.host, view.path, { recordHistory: false });
}

function goBack() {
  if (state.historyIndex <= 0) return;
  cancelModeReload();
  state.historyIndex -= 1;
  updateHistoryButtons();
  replayView(state.history[state.historyIndex]);
}

function goForward() {
  if (state.historyIndex >= state.history.length - 1) return;
  cancelModeReload();
  state.historyIndex += 1;
  updateHistoryButtons();
  replayView(state.history[state.historyIndex]);
}

function parseAddress(raw) {
  let s = String(raw || '').trim();
  if (!s) return null;
  if (s === 'mars://home' || s === 'nearnet://home' || s === 'home') return { type: 'home' };
  s = s.replace(/^https?:\/\//i, '');
  let host;
  let path;
  if (s.startsWith('/')) {
    host = (state.currentView && state.currentView.host) || 'earth.test';
    path = s;
  } else {
    const slash = s.indexOf('/');
    host = slash === -1 ? s : s.slice(0, slash);
    path = slash === -1 ? '/' : s.slice(slash);
  }
  if (!/^[a-z0-9.-]+$/i.test(host)) return null;
  if (!path.startsWith('/')) path = '/' + path;
  return { type: 'route', host: host.toLowerCase(), path };
}

/* ---------- Idempotent Actions & Receipt Reconciliation ---------- */
const { refreshActions, submitAction, reconcilePending } = createActions({
  state,
  $,
  setText,
  fmtBytes,
  postJson,
  logEvent,
  getTelemetry,
  setConfirmationPill,
  renderCheckoutExplainer,
});

/* ---------- Event Wiring & Initialization ---------- */
function isEditableTarget(target) {
  if (!target) return false;
  const tag = target.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable;
}

function bindEvents() {
  const dashboard = $('dashboard-guide');
  const copy = $('copy-dashboard');
  $('btn-dashboard').addEventListener('click', () => {
    copy.textContent = 'Copy';
    $('dashboard-status').hidden = true;
    dashboard.showModal();
  });
  for (const button of dashboard.querySelectorAll('[data-view]')) {
    button.addEventListener('click', async () => {
      const status = $('dashboard-status');
      const view = button.dataset.view;
      const url = 'http://127.0.0.1:8765/' + (view === 'architecture' ? 'architecture' : '');
      const pending = window.openDashboardView?.(view);
      const opened = pending ? await pending.catch(() => false) : false;
      status.textContent = opened ? 'Sent to your regular browser.' : 'Open this address in your regular browser: ' + url;
      status.hidden = false;
    });
  }
  copy.addEventListener('click', async () => {
    const command = dashboard.querySelector('code');
    try {
      await navigator.clipboard.writeText(command.textContent);
      copy.textContent = 'Copied';
    } catch {
      window.getSelection().selectAllChildren(command);
      copy.textContent = 'Copy manually';
    }
  });

  document.querySelectorAll('.mode-switch button').forEach((btn) => {
    btn.addEventListener('click', () => {
      applyMode(btn.dataset.mode);
    });
  });

  $('opt-predict')?.addEventListener('change', (e) => {
    state.predictEnabled = e.target.checked;
    logEvent(`Optional endpoint prediction -> ${state.predictEnabled ? 'ON' : 'OFF'}`);
    updateNavAvailability();
  });

  $('btn-link-toggle')?.addEventListener('click', () => { toggleLink(); });

  $('btn-carriage-deliver')?.addEventListener('click', () => deliverLiveReplica());
  $('btn-carriage-revoke')?.addEventListener('click', () => revokeLiveReplica());
  $('btn-carriage-open')?.addEventListener('click', () => {
    state.mode = 'archive';
    updateModeButtons();
    closeDrawer();
    navigate('earth.test', '/docs/orbital-relay');
  });

  document.querySelectorAll('.drawer-trigger').forEach((btn) => {
    btn.addEventListener('click', () => {
      if (state.activeDrawer === btn.dataset.drawer) closeDrawer();
      else openDrawer(btn.dataset.drawer);
    });
  });
  const tabs = Array.from(document.querySelectorAll('.drawer-tabs button'));
  tabs.forEach((tab, index) => {
    tab.setAttribute('aria-controls', 'panel-' + tab.dataset.drawer);
    tab.addEventListener('click', () => openDrawer(tab.dataset.drawer));
    tab.addEventListener('keydown', (ev) => {
      if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
      const next = { ArrowRight: index + 1, ArrowLeft: index - 1, Home: 0, End: tabs.length - 1 }[ev.key];
      if (next === undefined) return;
      ev.preventDefault();
      openDrawer(tabs[(next + tabs.length) % tabs.length].dataset.drawer);
    });
  });

  const tools = document.querySelector('.tools-wrap');
  const items = Array.from(tools.querySelectorAll('[role="menuitem"]'));
  tools.addEventListener('keydown', (ev) => {
    if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
    const index = items.indexOf(ev.target);
    if (index === -1 && !['ArrowDown', 'ArrowUp'].includes(ev.key)) return;
    const next = { ArrowDown: index + 1, ArrowUp: index < 0 ? -1 : index - 1,
      Home: 0, End: items.length - 1 }[ev.key];
    if (next === undefined) return;
    ev.preventDefault();
    toggleToolsMenu(true);
    items[(next + items.length) % items.length].focus();
  });
  tools.addEventListener('focusout', (ev) => {
    if (ev.relatedTarget && !tools.contains(ev.relatedTarget)) closeToolsMenu();
  });

  $('btn-drawer-close')?.addEventListener('click', closeDrawer);
  $('btn-ribbon-confirm')?.addEventListener('click', () => openDrawer('actions'));
  $('btn-tools')?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    toggleToolsMenu();
  });
  $('btn-nav-toggle')?.addEventListener('click', () => toggleMobileNav());
  $('btn-nav-close')?.addEventListener('click', closeMobileNav);
  $('drawer-backdrop')?.addEventListener('click', () => {
    closeToolsMenu();
    closeDrawer();
    closeMobileNav();
  });

  document.addEventListener('keydown', (ev) => {
    if (dashboard.open) return;
    if (ev.key === 'Escape') {
      if (help.matches(':popover-open')) { hideHelp(); return; }
      if (!$('tools-menu').hidden) $('btn-tools').focus();
      closeToolsMenu();
      closeDrawer();
      closeMobileNav();
      return;
    }
    const modalOpen = state.activeDrawer || $('nav-rail').classList.contains('open');
    if (ev.key === 'Tab' && modalOpen) {
      const items = drawerFocusable();
      if (!items.length) return;
      const first = items[0];
      const last = items[items.length - 1];
      if (ev.shiftKey && document.activeElement === first) {
        ev.preventDefault();
        last.focus();
      } else if (!ev.shiftKey && document.activeElement === last) {
        ev.preventDefault();
        first.focus();
      }
      return;
    }
    if (modalOpen || isEditableTarget(ev.target)) return;
    if (ev.altKey && ev.key === 'ArrowLeft') {
      ev.preventDefault();
      goBack();
      return;
    }
    if (ev.altKey && ev.key === 'ArrowRight') {
      ev.preventDefault();
      goForward();
      return;
    }
    if (state.activeDrawer || ev.metaKey || ev.ctrlKey || ev.altKey) return;
    const key = ev.key.toLowerCase();
    if (key === 'r') {
      ev.preventDefault();
      replayCurrentView();
    } else if (key === 'l') {
      ev.preventDefault();
      toggleLink();
    } else if (key === 't') {
      ev.preventDefault();
      const panel = $('tour-panel');
      setTourVisible(panel?.classList.contains('hidden') ?? true);
    } else if (key === 's') {
      ev.preventDefault();
      toggleMobileNav();
    }
  });

  document.addEventListener('click', (ev) => {
    const menu = $('tools-menu');
    if (menu && !menu.hidden && !ev.target.closest('.tools-wrap')) closeToolsMenu();
  });

  document.querySelectorAll('.nav-btn').forEach((btn) => {
    btn.addEventListener('click', () => navigate(btn.dataset.host, btn.dataset.path));
  });

  $('search-form')?.addEventListener('submit', (ev) => {
    ev.preventDefault();
    runSearch($('search-input').value);
  });
  $('btn-about-index')?.addEventListener('click', () => {
    closeDrawer();
    navigate('earth.test', '/docs/index');
  });

  // Landing page and rendered sub-pages use delegated clicks so the home view can be restored from markup.
  $('doc-viewport')?.addEventListener('click', (ev) => {
    const target = ev.target.closest ? ev.target.closest('button') : null;
    if (!target) return;
    if (target.id === 'btn-open-manual') {
      navigate('earth.test', '/docs/index');
      return;
    }
    if (target.id === 'btn-start-tour') {
      setTourVisible(true);
      const step = Number($('tour-next').dataset.step);
      if (step) runTourAction(step);
      return;
    }
    if (target.classList.contains('quick-site')) {
      navigate(target.dataset.host, target.dataset.path);
      return;
    }
    if (target.dataset && target.dataset.scenario) {
      runScenario(target.dataset.scenario);
    }
  });

  $('home').addEventListener('click', () => showHome({ recordHistory: !!state.currentView }));
  $('tour-next').addEventListener('click', () => {
    const step = Number($('tour-next').dataset.step);
    if (step) runTourAction(step);
    else setTourVisible(false);
  });
  $('btn-tour')?.addEventListener('click', () => {
    const panel = $('tour-panel');
    setTourVisible(panel?.classList.contains('hidden') ?? true);
  });
  $('btn-tour-steps')?.addEventListener('click', () => {
    const panel = $('tour-panel');
    const collapsed = panel?.classList.contains('collapsed') ?? false;
    setTourCollapsed(!collapsed);
  });
  $('btn-tour-reset')?.addEventListener('click', resetTour);
  document.querySelectorAll('.tour-action').forEach((btn) => {
    btn.addEventListener('click', () => runTourAction(Number(btn.dataset.tourAction)));
  });

  $('btn-back')?.addEventListener('click', goBack);
  $('btn-forward')?.addEventListener('click', goForward);
  $('btn-reload')?.addEventListener('click', () => replayCurrentView());
  $('address-form')?.addEventListener('submit', (ev) => {
    ev.preventDefault();
    const parsed = parseAddress($('address-input')?.value);
    if (!parsed) {
      showToast('Enter an address like https://earth.test/docs/index or mars://home');
      return;
    }
    if (parsed.type === 'home') {
      showHome();
    } else {
      navigate(parsed.host, parsed.path);
    }
  });

  $('btn-submit-action')?.addEventListener('click', () => submitAction({
    dropAck: $('chk-drop-ack')?.checked,
    expectedRevision: state.currentRevision,
  }));
  $('btn-reconcile')?.addEventListener('click', () => reconcilePending());
  $('btn-conflict')?.addEventListener('click', () => submitAction({
    dropAck: false,
    expectedRevision: state.currentRevision > 0 ? 0 : state.currentRevision + 1,
  }));
}

window.nearnet = {
  state,
  navigate,
  runSearch,
  submitAction,
  reconcilePending,
  refreshActions,
  getTelemetry,
  getCarriageStatus,
  refreshCarriageStatus,
  deliverLiveReplica,
  revokeLiveReplica,
  openDrawer,
  closeDrawer,
  toggleMobileNav,
  toggleLink,
  setLinkState,
  replayCurrentView,
  applyMode,
  showHome,
  goBack,
  goForward,
  runScenario,
  runTourAction,
  resetTour,
  evaluateTour,
};

function init() {
  const viewport = $('doc-viewport');
  if (viewport) LANDING_HTML = viewport.innerHTML;
  loadTour();
  bindEvents();
  updateModeButtons();
  updateLinkUI();
  updateDelayDisplay();
  updateHistoryButtons();
  setTourCollapsed(state.tourAutoCollapsed && state.tourDone.size > 0);
  evaluateTour();
  refreshActions();
  refreshCarriageStatus();
  getTelemetry().catch(() => {});
  updateNavAvailability();

  if (new URLSearchParams(window.location.search).get('auto') === '1') {
    navigate('earth.test', '/docs/index');
  }
}

init();
