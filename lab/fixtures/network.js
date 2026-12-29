// Own the timing stream and both views of the Mars–Relay–Earth link.
// The caller supplies the current browser state and the connectivity callback.
export function connectNetwork({state, $, setText, sourcePillClass, updateLinkUI}) {
  function updatePathStrip() {
    const mars = $('path-node-mars');
    const relay = $('path-node-relay');
    const earth = $('path-node-earth');
    const src = state.lastSource;
    const queued = state.carriageStatus?.relay_queue_for_mars?.items || 0;
    const live = state.linkUp && (src.startsWith('live-origin') || src.startsWith('origin-error'));
    const local = ['cache', 'archive', 'local'].includes(sourcePillClass(src));

    // Only the Mars–Relay link is switched. The last result is independent
    // of current connectivity, e.g. after reconnecting from a failed search.
    $('path-link-mr').classList.toggle('down', !state.linkUp);
    for (const link of [$('path-link-mr'), $('path-link-re')]) {
      link.classList.toggle('is-live', live);
    }
    for (const node of [mars, relay, earth]) {
      node.classList.toggle('is-live', live);
    }
    mars.classList.toggle('is-active', local);
    mars.classList.toggle('is-error', !live && sourcePillClass(src) === 'denied');
    relay.classList.toggle('is-queued', queued > 0);
    $('path-relay-queue').classList.toggle('visible', queued > 0);
    setText('path-relay-queue', queued ? queued + ' queued' : '');
    $('replica-path-link-mr').classList.toggle('down', !state.linkUp);
    $('replica-path-relay-queue').classList.toggle('visible', queued > 0);
    setText('replica-path-relay-queue', queued ? queued + ' queued' : '');
  }

  // Gate timestamps and Firefox share the local machine's clock. Anchor each
  // animation to its actual start, even if the event arrives several frames late.
  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
  const hops = new EventSource('/api/hops');
  const strip = $('path-strip');
  const replicaStrip = strip.cloneNode(true);
  for (const el of [replicaStrip, ...replicaStrip.querySelectorAll('[id]')]) el.id = 'replica-' + el.id;
  $('panel-replica').prepend(replicaStrip);
  const help = $('path-help');
  function hideHelp() {
    help.hidePopover();
  }
  function updateHint() {
    $('path-hint').textContent = hops.readyState !== EventSource.OPEN
      ? 'Connecting to the timing feed…'
      : state.linkUp ? 'A solid line means the link is available.'
        : 'The dashed link is offline. Signed items wait at Relay until reconnect.';
  }
  hops.onopen = hops.onerror = updateHint;
  function showHelp(path) {
    updateHint();
    help.showPopover();
    const box = path.getBoundingClientRect();
    help.style.left = Math.max(8, Math.min(innerWidth - help.offsetWidth - 8,
      box.left + (box.width - help.offsetWidth) / 2)) + 'px';
    help.style.top = (box.bottom + help.offsetHeight + 8 <= innerHeight
      ? box.bottom + 8 : Math.max(8, box.top - help.offsetHeight - 8)) + 'px';
  }
  for (const path of [strip, replicaStrip]) {
    path.onpointerenter = e => { if (e.pointerType === 'mouse') showHelp(path); };
    path.onpointerleave = e => { if (e.pointerType === 'mouse') hideHelp(); };
    path.onfocus = path.onclick = () => showHelp(path);
    path.onblur = hideHelp;
  }
  document.addEventListener('pointerdown', e => {
    if (!e.target.closest('.path-strip, #path-help')) hideHelp();
  });
  window.addEventListener('resize', hideHelp);
  window.addEventListener('scroll', hideHelp, true);
  hops.onmessage = ({ data }) => {
    const event = JSON.parse(data);
    if (!Array.isArray(event)) {
      if ('online' in event) {
        state.linkUp = event.online;
        updateLinkUI();
      }
      if ('queued' in event) {
        state.carriageStatus = { ...state.carriageStatus, relay_queue_for_mars: { items: event.queued } };
        updatePathStrip();
      }
      return;
    }
    if (reducedMotion.matches || document.hidden) return;
    const [hop, startUs, durationUs, reverse, transport] = event;
    animateChunk($('path-link-' + hop), startUs, durationUs, reverse, transport);
    if (transport && state.activeDrawer === 'replica') {
      animateChunk($('replica-path-link-' + hop), startUs, durationUs, reverse, transport);
    }
  };

  function animateChunk(link, startUs, durationUs, reverse, transport) {
    const key = transport + '/' + startUs + '/' + reverse;
    if (!durationUs) {
      for (const motion of link.getAnimations({ subtree: true })) {
        if (motion.id === key) motion.cancel();
      }
      return;
    }
    const start = startUs / 1000 - performance.timeOrigin;
    const duration = durationUs / 1000;
    if (start + duration <= performance.now()) return;

    // Keep independent lifetimes for cancellation. CSS shows only the first
    // active arrow in each direction, so overlapping chunks share a marker.
    const packet = document.createElement('span');
    packet.className = 'path-packet ' + (reverse ? 'to-mars' : 'to-earth');
    if (transport) packet.dataset.transport = transport;
    link.querySelector('.path-link-line').append(packet);
    const motion = packet.animate([
      { left: '0px', opacity: 1 },
      { left: 'calc(100% - 12px)', opacity: 1 },
    ], { duration, direction: reverse ? 'reverse' : 'normal' });
    motion.id = key;
    motion.startTime = start;
    motion.onfinish = motion.oncancel = () => packet.remove();
  }
  reducedMotion.addEventListener('change', () => {
    if (reducedMotion.matches) {
      for (const path of [strip, replicaStrip]) {
        for (const motion of path.getAnimations({ subtree: true })) motion.cancel();
      }
    }
  });

  return { updatePathStrip, help, hideHelp, updateHint };
}
