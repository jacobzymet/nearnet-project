export function userFacingError(error: unknown, fallback: string): string {
  if (error instanceof Error) {
    const message = error.message.trim();
    if (message) return message;
  } else if (typeof error === "string") {
    const message = error.trim();
    if (message) return message;
  }
  return fallback;
}

export function logClientError(context: string, error: unknown): void {
  if (typeof console !== "undefined" && typeof console.warn === "function") {
    console.warn(`[nearnet-dashboard] ${context}`, error);
  }
}
