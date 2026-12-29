// Idempotent action submission, persistent journal rendering, and read-only receipt reconciliation.

function isValidConfirmation(resp, data, actionId) {
  return Boolean(
    resp && resp.ok && data && data.ok === true
    && data.action_id === actionId
    && Number.isSafeInteger(data.commit_seq) && data.commit_seq >= 1
    && Number.isSafeInteger(data.revision) && data.revision >= 1,
  );
}

/**
 * Normalize an action receipt from any path (submit response, reconciliation,
 * or stored journal record) into one consistent shape for checkout rendering.
 */
export function normalizeCheckoutResult(record) {
  if (!record) return null;
  const receipt = record.response || record.data || {};
  const revision = receipt.revision ?? receipt.committed_rev ?? record.committed_revision ?? record.revision ?? null;
  const deduplicated = Boolean(receipt.deduplicated ?? record.deduplicated);
  return {
    action_id: record.action_id,
    status: record.status || 'idle',
    revision,
    deduplicated,
  };
}

export function createActions({
  state,
  $,
  setText,
  fmtBytes,
  postJson,
  logEvent,
  getTelemetry,
  setConfirmationPill,
  renderCheckoutExplainer,
}) {
  async function refreshActions() {
    const r = await fetch('/api/actions', { cache: 'no-store' });
    const data = await r.json();
    const box = $('action-journal');
    if (!box) return data.actions || [];
    box.textContent = '';
    const actions = (data.actions || []).sort((a, b) => a.updated_at - b.updated_at);
    state.actions = actions;
    const checkout = $('checkout-status');
    const order = actions.find((a) => a.action_id === checkout?.dataset.order);
    if (order?.status === 'confirmed') {
      renderCheckoutExplainer(checkout, order);
    }
    let uncertainCount = 0;
    for (const a of actions) {
      if (['uncertain', 'queued', 'in_flight'].includes(a.status)) uncertainCount += 1;
      if (a.status === 'confirmed') state.currentRevision = Math.max(state.currentRevision, a.committed_revision);
    }
    setText('actions-badge', uncertainCount > 0 ? String(uncertainCount) : '');

    if (!actions.length) {
      const empty = document.createElement('div');
      empty.className = 'empty-note';
      empty.textContent = 'No state-changing actions submitted yet.';
      box.appendChild(empty);
      const wrap = $('confirm-wrap');
      if (wrap) wrap.hidden = true;
      return actions;
    }
    for (const a of actions.slice().reverse()) {
      const d = document.createElement('div');
      d.className = 'log-entry journal-entry';

      const head = document.createElement('div');
      head.className = 'journal-head';
      const idEl = document.createElement('span');
      idEl.className = 'journal-id';
      idEl.textContent = a.action_id;
      const statusPill = document.createElement('span');
      const stCls = a.status === 'confirmed' ? 'confirmed'
        : a.status === 'uncertain' ? 'uncertain'
          : (a.status === 'conflict' || a.status === 'rejected') ? 'conflict'
            : a.status === 'in_flight' ? 'live' : 'idle';
      statusPill.className = `pill ${stCls}`;
      statusPill.textContent = a.status;
      head.append(idEl, statusPill);

      const meta = document.createElement('div');
      meta.className = 'journal-meta';
      const parts = [
        `rev ${a.committed_revision ?? '-'}`,
        `attempts ${a.attempts}`,
        `dedup ${a.deduplicated ? 'yes' : 'no'}`,
      ];
      if (a.conflict_reason) parts.push(`reason: ${a.conflict_reason}`);
      meta.textContent = parts.join(' · ');

      d.append(head, meta);
      if (a.payload && typeof a.payload.note === 'string' && a.payload.note.trim()) {
        const noteEl = document.createElement('div');
        noteEl.className = 'journal-note';
        noteEl.textContent = a.payload.note;
        d.appendChild(noteEl);
      }
      box.appendChild(d);
    }
    const latest = actions.find((a) => a.action_id === state.lastActionId) ?? actions.at(-1);
    const detail = latest.deduplicated ? 'no-dup' : (latest.committed_revision ? `rev ${latest.committed_revision}` : '');
    setConfirmationPill(latest.status, detail);
    return actions;
  }

  async function recordStep(action_id, to, note, fields = {}) {
    const { resp, data } = await postJson('/api/action/transition', { action_id, to, note, ...fields });
    if (!resp.ok || data.status !== to) throw new Error('Journal update failed');
  }

  // Only a queued action can initiate a mutation. After dispatch the status
  // endpoint is read-only, even if the browser never saw the original response.
  async function settleAction(action, dropAck = false) {
    const { action_id, payload, expected_revision } = action;
    const lookup = action.status !== 'queued';
    state.lastActionId = action_id;
    let data = null;
    let status = 'uncertain';
    try {
      if (!lookup) {
        await recordStep(action_id, 'in_flight', 'dispatched over relay');
        setConfirmationPill('in_flight', action_id);
      }
      let resp;
      try {
        resp = await fetch('https://earth.test/api/actions' + (lookup ? '/status' : ''), {
          method: 'POST', redirect: 'error', cache: 'no-store',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ action_id, payload, expected_revision, drop_ack: !lookup && dropAck }),
        });
        data = await resp.json();
      } catch (_) { /* Ambiguous delivery. Only a later receipt can resolve it. */ }
      if (isValidConfirmation(resp, data, action_id)) {
        await recordStep(action_id, 'confirmed', 'origin receipt verified', {
          commit_seq: data.commit_seq, committed_rev: data.revision,
          deduplicated: data.deduplicated === true,
        });
        status = 'confirmed';
      } else if (resp?.status === 409 && data?.action_id === action_id && data.ok === false) {
        await recordStep(action_id, 'conflict', 'origin conflict', { conflict_reason: data.error });
        status = 'conflict';
      } else if (!lookup || action.status === 'in_flight') {
        await recordStep(action_id, 'uncertain', 'no matching receipt');
      }
    } catch (_) {
      logEvent('Journal unavailable or changed. Check the saved record before continuing.');
    }
    await refreshActions();
    const totals = await getTelemetry().catch(() => null);
    if (totals) {
      setText('ribbon-total-bytes', fmtBytes(totals.mars_bytes));
      setText('inspect-relay-bytes', fmtBytes(totals.relay_bytes));
    }
    logEvent(`Action ${action_id} · ${status}`);
    return { action_id, status, data };
  }

  async function submitAction({ dropAck, expectedRevision, customId, note: noteOverride }) {
    const drawerNote = $('action-note')?.value || 'Idempotent action test';
    const note = noteOverride !== undefined ? noteOverride : drawerNote;
    const action_id = customId || crypto.randomUUID();
    const { resp, data: created } = await postJson('/api/action/create', {
      action_id, origin: 'earth.test', path: '/api/actions',
      payload: { note, region: 'mars-local' }, expected_revision: expectedRevision,
    });
    if (!resp.ok || created.action_id !== action_id) {
      const status = resp.status === 409 ? 'conflict' : 'rejected';
      setConfirmationPill(status, 'not sent');
      return { action_id, status };
    }
    if (['rejected', 'conflict'].includes(created.status)) return { action_id, status: created.status };
    const result = await settleAction(created, dropAck);
    return { action_id, status: result.status, response: result.data };
  }

  async function reconcilePending() {
    const actions = await refreshActions();
    const results = [];
    for (const a of actions) {
      if (['queued', 'uncertain', 'in_flight'].includes(a.status)) results.push(await settleAction(a));
    }
    return results;
  }

  return { refreshActions, submitAction, reconcilePending };
}
