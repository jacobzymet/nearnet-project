// Guided tour state, progress persistence, and scripted demo scenarios.

const TOUR_KEY = 'nearnet-tour-v1';
const TOUR_COUNT = 6;
const TOUR_SHORT = {
  1: 'Load the encyclopedia live from Earth.',
  2: 'Reopen the encyclopedia from the browser cache.',
  3: 'Cut the Earth link.',
  4: 'Open a saved page while offline.',
  5: 'Deliver the signed news story to Mars.',
  6: 'Revoke, reconnect, and reload.',
};
const TOUR_TEXT_ALL_DONE =
  'Tour complete — you have seen live, cached, offline, signed delivery and revocation.';

export function createTour({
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
}) {
  function saveTour() {
    try {
      localStorage.setItem(TOUR_KEY, JSON.stringify(Array.from(state.tourDone).sort()));
    } catch (_) { /* storage may be unavailable */ }
  }

  function loadTour() {
    try {
      const raw = localStorage.getItem(TOUR_KEY);
      if (!raw) return;
      const arr = JSON.parse(raw);
      if (Array.isArray(arr)) {
        arr.forEach((n) => {
          if (Number.isInteger(n) && n >= 1 && n <= TOUR_COUNT) state.tourDone.add(n);
        });
        if (state.tourDone.size > 0) state.tourAutoCollapsed = true;
      }
    } catch (_) { /* ignore malformed storage */ }
  }

  function setTourCollapsed(collapsed) {
    const panel = $('tour-panel');
    const list = $('tour-steps');
    const btn = $('btn-tour-steps');
    if (panel) panel.classList.toggle('collapsed', collapsed);
    if (list) list.hidden = false;
    if (btn) {
      btn.setAttribute('aria-expanded', String(!collapsed));
      btn.textContent = collapsed ? 'Steps' : 'Hide';
    }
  }

  function evaluateTour() {
    if (state.everLive) state.tourDone.add(1);
    if (state.everCache) state.tourDone.add(2);
    if (!state.linkUp) state.tourDone.add(3);
    if (state.everOfflineRead) state.tourDone.add(4);
    if (state.everDelivered) state.tourDone.add(5);
    if (state.everRevoked) state.tourDone.add(6);

    const doneCount = Array.from(state.tourDone).filter((n) => n >= 1 && n <= TOUR_COUNT).length;
    let current = null;
    for (let i = 1; i <= TOUR_COUNT; i += 1) {
      if (!state.tourDone.has(i)) { current = i; break; }
    }

    saveTour();
    setText('tour-progress', `${doneCount} of ${TOUR_COUNT}`);
    const chip = $('tour-chip');
    if (chip) {
      chip.textContent = `${doneCount}/${TOUR_COUNT}`;
      chip.hidden = doneCount === 0 || !state.tourOpened;
    }
    const start = $('btn-start-tour');
    if (start) {
      start.textContent = !doneCount ? 'Start guided tour →' : current ? 'Continue tour →' : 'Review tour';
    }
    const next = $('tour-next');
    next.dataset.step = String(current || 0);
    if (!next.disabled) next.textContent = current ? 'Run step ' + current : 'Finish';
    setText('tour-current-text', current ? TOUR_SHORT[current] : TOUR_TEXT_ALL_DONE);

    document.querySelectorAll('.tour-step').forEach((li) => {
      const n = Number(li.dataset.tourStep);
      const done = state.tourDone.has(n);
      li.classList.toggle('done', done);
      li.classList.toggle('current', !done && current === n);
      const marker = li.querySelector('.tour-marker');
      if (marker) marker.textContent = done ? '✓' : String(n);
    });

    if (doneCount >= 1 && !state.tourAutoCollapsed) {
      state.tourAutoCollapsed = true;
      setTourCollapsed(true);
    }
  }

  function setTourVisible(visible) {
    const panel = $('tour-panel');
    const btn = $('btn-tour');
    if (panel) panel.classList.toggle('hidden', !visible);
    if (btn) btn.setAttribute('aria-expanded', String(visible));
    if (visible) {
      state.tourOpened = true;
      setTourCollapsed(false);
      evaluateTour();
    }
  }

  function resetTour() {
    state.tourDone.clear();
    state.everLive = false;
    state.everCache = false;
    state.everOfflineRead = false;
    state.everDelivered = false;
    state.everRevoked = false;
    state.tourAutoCollapsed = false;
    saveTour();
    evaluateTour();
    setTourVisible(true);
    setTourCollapsed(false);
    const withdrawn = state.carriageStatus?.mars_doc_status?.status === 'revoked';
    showToast(withdrawn
      ? 'Tour restarted. The previous signed copy is withdrawn; running step 5 or Send Signed Copy to Mars issues a new signed version and restores access.'
      : 'Tour restarted. Use Run step or follow any step yourself.');
  }

  async function runTourAction(step) {
    const controls = document.querySelectorAll('#tour-next, .tour-action, #btn-tour-reset, #btn-start-tour');
    if ($('tour-next').disabled) return;
    controls.forEach((button) => { button.disabled = true; });
    $('tour-next').textContent = 'Running step ' + step + '…';
    setTourCollapsed(true);
    try {
      if (step === 1) {
        await ensureLink(true, { announce: false });
        applyMode('gateway', { autoReplay: false });
        await navigate('earth.test', '/docs/index');
      } else if (step === 2) {
        await ensureLink(true, { announce: false });
        applyMode('predict', { autoReplay: false });
        await navigate('earth.test', '/docs/index');
        await navigate('earth.test', '/docs/index');
      } else if (step === 3) {
        if (state.linkUp) await setLinkState(false);
        else evaluateTour();
      } else if (step === 4) {
        await ensureLink(false, { announce: false });
        applyMode('archive', { autoReplay: false });
        await navigate('earth.test', '/docs/index');
      } else if (step === 5) {
        await ensureLink(true, { announce: false });
        applyMode('archive', { autoReplay: false });
        const st = await refreshCarriageStatus();
        const docSt = st?.mars_doc_status;
        const wasRevoked = docSt?.status === 'revoked';
        const wasExpired = docSt?.status === 'expired';
        if (!(docSt?.status === 'hit' && docSt?.allowed)) {
          const res = await deliverLiveReplica();
          if (res?.ok && wasRevoked) {
            showToast(`Issued new signed version (v${res.version}) to restore access after withdrawal.`);
          } else if (res?.ok && wasExpired) {
            showToast(`Issued fresh signed version (v${res.version}) after the previous copy expired.`);
          }
        }
        await navigate('earth.test', '/docs/orbital-relay');
      } else if (step === 6) {
        await ensureLink(true, { announce: false });
        applyMode('archive', { autoReplay: false });
        const st = await refreshCarriageStatus();
        if (!(st?.mars_doc_status?.status === 'hit' && st?.mars_doc_status?.allowed)) {
          await deliverLiveReplica();
        }
        await ensureLink(false, { announce: false });
        await revokeLiveReplica();
        await ensureLink(true, { announce: false });
        await refreshCarriageStatus();
        await navigate('earth.test', '/docs/orbital-relay');
      }
      evaluateTour();
    } catch (err) {
      showToast(`Tour step failed: ${String(err)}`);
    } finally {
      controls.forEach((button) => { button.disabled = false; });
      evaluateTour();
    }
  }

  async function runScenario(name) {
    try {
      if (name === 'offline-archive') {
        applyMode('archive', { autoReplay: false });
        await ensureLink(false, { announce: false });
        const page = await navigate('earth.test', '/docs/index');
        if (page?.ok && !page.navDeltaBytes) showToast('Earth link cut — this page opens from Mars with 0 B of link traffic.');
      } else if (name === 'prefetch-outage') {
        await ensureLink(true, { announce: false });
        applyMode('predict', { autoReplay: false });
        const pred = $('opt-predict');
        if (pred) pred.checked = true;
        state.predictEnabled = true;
        updateModeButtons();
        await navigate('earth.test', '/docs/index');
        await ensureLink(false, { announce: false });
        const page = await navigate('earth.test', '/docs/caching-semantics');
        if (page?.ok && !page.navDeltaBytes) showToast('The saved page opened offline at 0 B.');
      } else if (name === 'signed-news') {
        await ensureLink(true, { announce: false });
        applyMode('archive', { autoReplay: false });
        const st = await refreshCarriageStatus();
        const wasRevoked = st?.last_bundle_revoked || st?.mars_doc_status?.status === 'revoked';
        if (!(st?.mars_doc_status?.status === 'hit' && st?.mars_doc_status?.allowed)) {
          await deliverLiveReplica();
        }
        const page = await navigate('earth.test', '/docs/orbital-relay');
        if (page?.ok) {
          showToast(wasRevoked
            ? 'A new signed version was delivered to Mars, restoring offline access at 0 B.'
            : 'This story is a signed copy delivered to Mars — read it offline at 0 B.');
        }
      } else if (name === 'lost-order') {
        await ensureLink(true, { announce: false });
        applyMode('gateway', { autoReplay: false });
        await navigate('earth.test', '/checkout');
      }
      evaluateTour();
    } catch (err) {
      showToast(`Scenario failed: ${String(err)}`);
    }
  }

  return {
    saveTour,
    loadTour,
    evaluateTour,
    setTourCollapsed,
    setTourVisible,
    resetTour,
    runTourAction,
    runScenario,
  };
}
