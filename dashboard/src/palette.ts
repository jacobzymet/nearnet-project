// Centralized color palette mirroring the CSS custom properties in
// `styles/tokens.css`. Canvas rendering cannot read CSS variables synchronously
// without a style lookup, so static values are kept here and verified against
// the stylesheet in the unit tests.

export const PALETTE = {
  paper: "#f3f5f8",
  surface: "#ffffff",
  inset: "#edf1f6",
  rule: "#dbe1e9",
  ruleStrong: "#bbc6d3",
  ruleFaint: "#e6ebf2",
  ruleHairline: "#e5eaf0",
  ruleSpine: "#98a9bd",
  ink: "#152139",
  inkMuted: "#38485f",
  inkSubtle: "#54647a",
  inkDim: "#53647a",
  rust: "#bc3f1a",
  rustDark: "#973211",
  steel: "#275fb1",
  pine: "#197253",
  ochre: "#885708",
  spaceBg: "#101b31",
  spaceMid: "#101b31",
  spaceDeep: "#080f20",
  spaceField: "#1b3051",
  spacePanel: "#10192c",
  spaceInk: "#091328",
  spaceNodeOutline: "#101b31",
  star: "#e6efff",
  trailStation: "#b6c6da",
  linkUp: "#72c4ff",
  linkOccluded: "#e2ad62",
  linkOutage: "#ff744b",
  bundleRequest: "#ffe48b",
  bundleResponse: "#60f2bf",
  bodySun: "#ffb65c",
  bodyEarth: "#479bff",
  bodyMars: "#f1693d",
  bodyMoon: "#c8cdd5",
  bodyHighlight: "#f5f1e8",
  roleClient: "#d96b43",
  roleRelay: "#e2c275",
  labelLight: "#f7faff",
  labelMuted: "#d0ddf1",
  labelPill: "#0a0e14",
  policyDirect: "#bc3f1a",
  policyStaticDtn: "#ad7204",
  policyCgr: "#275fb1",
  policyCacheCgr: "#197253",
  waterfallWait: "#ad7204",
  waterfallTx: "#275fb1",
  waterfallProp: "#7a5484",
  svgLabelText: "#e6e0d5",
  studyBar: "#d8e9df",
} as const;

export type PaletteKey = keyof typeof PALETTE;

export const PALETTE_TOKENS: Record<PaletteKey, string> = {
  paper: "--nn-paper",
  surface: "--nn-surface",
  inset: "--nn-inset",
  rule: "--nn-rule",
  ruleStrong: "--nn-rule-strong",
  ruleFaint: "--nn-rule-faint",
  ruleHairline: "--nn-rule-hairline",
  ruleSpine: "--nn-rule-spine",
  ink: "--nn-ink",
  inkMuted: "--nn-ink-muted",
  inkSubtle: "--nn-ink-subtle",
  inkDim: "--nn-ink-dim",
  rust: "--nn-rust",
  rustDark: "--nn-rust-dark",
  steel: "--nn-steel",
  pine: "--nn-pine",
  ochre: "--nn-ochre",
  spaceBg: "--nn-space-bg",
  spaceMid: "--nn-space-mid",
  spaceDeep: "--nn-space-deep",
  spaceField: "--nn-space-field",
  spacePanel: "--nn-space-panel",
  spaceInk: "--nn-space-ink",
  spaceNodeOutline: "--nn-space-node-outline",
  star: "--nn-star",
  trailStation: "--nn-trail-station",
  linkUp: "--nn-link-up",
  linkOccluded: "--nn-link-occluded",
  linkOutage: "--nn-link-outage",
  bundleRequest: "--nn-bundle-request",
  bundleResponse: "--nn-bundle-response",
  bodySun: "--nn-body-sun",
  bodyEarth: "--nn-body-earth",
  bodyMars: "--nn-body-mars",
  bodyMoon: "--nn-body-moon",
  bodyHighlight: "--nn-body-highlight",
  roleClient: "--nn-role-client",
  roleRelay: "--nn-role-relay",
  labelLight: "--nn-label-light",
  labelMuted: "--nn-label-muted",
  labelPill: "--nn-label-pill",
  policyDirect: "--nn-policy-direct",
  policyStaticDtn: "--nn-policy-static-dtn",
  policyCgr: "--nn-policy-cgr",
  policyCacheCgr: "--nn-policy-cache-cgr",
  waterfallWait: "--nn-waterfall-wait",
  waterfallTx: "--nn-waterfall-tx",
  waterfallProp: "--nn-waterfall-prop",
  svgLabelText: "--nn-svg-label-text",
  studyBar: "--nn-study-bar",
};

export const POLICY_COLORS: Record<string, string> = {
  direct: PALETTE.policyDirect,
  static_dtn: PALETTE.policyStaticDtn,
  cgr: PALETTE.policyCgr,
  cache_cgr: PALETTE.policyCacheCgr,
};

export const MUTED_BODY_COLORS: Record<string, string> = {
  sun: PALETTE.bodySun,
  earth: PALETTE.bodyEarth,
  mars: PALETTE.bodyMars,
  moon: PALETTE.bodyMoon,
};

function parseHexColor(hex: string): [number, number, number] {
  const match = /^#([0-9a-fA-F]{6})$/.exec(hex);
  if (!match) throw new Error(`Expected a six-digit hex color, got ${hex}`);
  const digits = match[1];
  if (digits === undefined) throw new Error(`Expected a six-digit hex color, got ${hex}`);
  return [
    Number.parseInt(digits.slice(0, 2), 16),
    Number.parseInt(digits.slice(2, 4), 16),
    Number.parseInt(digits.slice(4, 6), 16),
  ];
}

export function withAlpha(hex: string, alpha: number): string {
  if (!Number.isFinite(alpha) || alpha < 0 || alpha > 1) {
    throw new RangeError(`Alpha must be between 0 and 1, got ${String(alpha)}`);
  }
  const [r, g, b] = parseHexColor(hex);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function policyColor(policy: string): string {
  return POLICY_COLORS[policy] ?? PALETTE.ink;
}

export function policyColorClass(policy: string): string {
  switch (policy) {
    case "direct":
      return "nn-policy-fill-direct";
    case "static_dtn":
      return "nn-policy-fill-static-dtn";
    case "cgr":
      return "nn-policy-fill-cgr";
    case "cache_cgr":
      return "nn-policy-fill-cache-cgr";
    default:
      return "nn-policy-fill-other";
  }
}

export function bodyColor(bodyId: string): string {
  return MUTED_BODY_COLORS[bodyId] ?? PALETTE.bodyMoon;
}

export function roleColor(role: string | null): string {
  if (role === "authority") return PALETTE.linkUp;
  if (role === "client") return PALETTE.roleClient;
  return PALETTE.roleRelay;
}

export function canvasFontSans(weight: number, sizePx: number): string {
  return `${weight} ${sizePx}px -apple-system, BlinkMacSystemFont, sans-serif`;
}

export function canvasFontMono(weight: number, sizePx: number): string {
  return `${weight} ${sizePx}px ui-monospace, SFMono-Regular, Menlo, monospace`;
}
