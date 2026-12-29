// Response details reflect the completed request even after a link or mode change.
export const fmtBytes = (n) => `${Number(n || 0).toLocaleString('en-US')} B`;

export function sourcePillClass(source) {
  if (source === 'live-carriage-replica (mTLS)') return 'local';
  if (
    source.startsWith('live-carriage-revoked')
    || source.startsWith('live-carriage-expired')
    || source.startsWith('live-carriage-uncertain-clock')
    || source.startsWith('live-carriage-empty')
    || source.startsWith('live-carriage-denied')
    || source.startsWith('archive-revoked')
    || source.startsWith('archive-expired')
    || source.startsWith('archive-uncertain-clock')
  ) return 'denied';
  if (source.startsWith('live-origin')) return 'live';
  if (source.includes('cache')) return 'cache';
  if (source.startsWith('authorized-labeled-archive')) return 'archive';
  if (source === 'mars-local-service') return 'local';
  if (source.includes('denied') || source.includes('blocked') || source.includes('error') || source.includes('unreachable') || source.includes('offline')) return 'denied';
  return 'idle';
}

const response = (label, explanation, summary) => ({ label, explanation, summary });

export const outcomes = {
  'live-origin (via relay)': response(
    'Live from Earth',
    'Firefox sent the request through Relay to Earth. The response crossed both links on its way back to Mars.',
    (bytes, ms) => `${bytes} over the link in ${ms} ms.`,
  ),
  'browser-http-cache': response(
    'Browser Cache',
    'Firefox reused a copy on Mars. A previous visit paid the cost of fetching it from Earth.',
    () => '0 B over the link — no Earth request.',
  ),
  'endpoint-prediction-cache': response(
    'Prefetched Copy',
    'Firefox fetched this link before you opened it. Look under Prefetch for the cost of loading links ahead of time.',
    () => '0 B over the link — prefetched earlier.',
  ),
  'live-carriage-replica (mTLS)': response(
    'Signed Copy on Mars',
    'Mars served a signed copy it received through Relay. Delivery used a separate connection, so its bytes appear under Signed transfers.',
    () => '0 B over the link; publisher signature verified.',
  ),
  'live-carriage-empty (404)': response(
    'Not Delivered Yet',
    'Mars has no copy of this bulletin yet. Open Tools → Replica to deliver it from Earth.',
    () => 'Not delivered yet — send a signed copy from Earth to read it offline.',
  ),
  'live-carriage-revoked (410)': response(
    'Revoked Copy (410)',
    'Mars received a signed withdrawal from Earth. It can now refuse this copy even while offline. Issuing a new signed version can restore access.',
    () => 'Withdrawn by signed revocation; Mars removed the copy.',
  ),
  'live-carriage-expired (410)': response(
    'Expired Copy (410)',
    'The signed copy on Mars passed its freshness lifetime without any publisher revocation. Deliver a new signed copy from Earth to renew it.',
    () => 'Expired on Mars — freshness lifetime elapsed without revocation.',
  ),
  'live-carriage-uncertain-clock (410)': response(
    'Clock Uncertain (410)',
    'Clock uncertainty exceeds the remaining freshness window, so Mars refuses to serve a copy that may be expired.',
    () => 'Refused because clock uncertainty exceeds remaining lifetime.',
  ),
  'archive-revoked (410)': response(
    'Revoked Archive Copy (410)',
    'A signed publisher revocation withdrew this preloaded archive copy.',
    () => 'Preloaded archive copy withdrawn by publisher revocation.',
  ),
  'archive-expired (410)': response(
    'Expired Archive Copy (410)',
    'This preloaded archive copy passed its freshness lifetime.',
    () => 'Preloaded archive copy expired on Mars.',
  ),
  'archive-uncertain-clock (410)': response(
    'Clock Uncertain (410)',
    'Clock uncertainty exceeds the remaining freshness window for this preloaded archive copy.',
    () => 'Preloaded archive copy refused due to clock uncertainty.',
  ),
  'authorized-labeled-archive (vault)': response(
    'Preloaded Mars Archive',
    'Mars verified a signed copy installed during setup. This page was available before the first visit.',
    () => '0 B over the link.',
  ),
  'authorized-labeled-archive-search (vault)': response(
    'Archive Search',
    'Mars searched its local collection. Pages available only on Earth cannot appear here.',
    bytes => `Searched copies saved on Mars — ${bytes} over the link.`,
  ),
  'live-origin-search (via relay)': response(
    'Live Earth Search',
    'Earth searched its index and returned matching pages through Relay.',
    (bytes, ms) => `Searched Earth live — ${bytes} over the link in ${ms} ms.`,
  ),
  'mars-local-service': response(
    'Mars Local Site',
    'This site runs on Mars, so it can answer directly during an Earth outage.',
    () => '0 B over the link; works offline.',
  ),
  'blocked-acl (403)': response(
    'Blocked by Access Rule',
    'The relay does not allow this destination. Reconnecting cannot change that rule.',
    () => 'Blocked at the Mars gateway.',
  ),
  'unreachable / outage': response(
    'Earth Unreachable',
    'The request failed. Check the connection and open Tools → Log for details.',
    bytes => `The request used ${bytes} before it failed.`,
  ),
  'search-offline': response(
    'Search Offline',
    'The search failed. Check the selected mode and try again.',
  ),
};

export function describeOutcome({ source, navDeltaBytes, elapsed, statusCode, query }) {
  const summary = outcomes[source]?.summary;
  if (summary) return summary(fmtBytes(navDeltaBytes), Number(elapsed || 0).toLocaleString('en-US'));
  if (source.startsWith('origin-error')) {
    return `Earth returned HTTP ${statusCode}.`;
  }
  if (source.startsWith('live-carriage-denied') || source.startsWith('archive-denied')) {
    return `Mars refused to serve this copy (HTTP ${statusCode}).`;
  }
  if (query) return `Search completed (${statusCode}).`;
  return '';
}
