export const BROWSER_AUTH_REQUIRED_EVENT = "quantaflow:browser-auth-required";
export const BROWSER_AUTH_CHANGED_EVENT = "quantaflow:browser-auth-changed";

const TOKEN_STORAGE_KEY = "quantaflow-browser-bearer";
let pendingTokenRequest: { promise: Promise<string | null>; resolve: (token: string | null) => void } | null = null;

export function getBrowserBearerToken(): string | null {
  try { return window.sessionStorage.getItem(TOKEN_STORAGE_KEY); }
  catch { return null; }
}

export function hasBrowserBearerToken(): boolean {
  return getBrowserBearerToken() !== null;
}

export function clearBrowserBearerToken(): void {
  const hadToken = getBrowserBearerToken() !== null;
  try { window.sessionStorage.removeItem(TOKEN_STORAGE_KEY); } catch { /* storage may be disabled */ }
  if (hadToken) window.dispatchEvent(new Event(BROWSER_AUTH_CHANGED_EVENT));
}

export function submitBrowserBearerToken(token: string): void {
  const normalized = token.trim();
  if (!normalized) throw new Error("A bearer token is required.");
  window.sessionStorage.setItem(TOKEN_STORAGE_KEY, normalized);
  window.dispatchEvent(new Event(BROWSER_AUTH_CHANGED_EVENT));
  pendingTokenRequest?.resolve(normalized);
  pendingTokenRequest = null;
}

export function cancelBrowserBearerPrompt(): void {
  pendingTokenRequest?.resolve(null);
  pendingTokenRequest = null;
}

export function requestBrowserBearerToken(): Promise<string | null> {
  if (pendingTokenRequest) return pendingTokenRequest.promise;
  let resolve!: (token: string | null) => void;
  const promise = new Promise<string | null>((complete) => { resolve = complete; });
  pendingTokenRequest = { promise, resolve };
  window.dispatchEvent(new Event(BROWSER_AUTH_REQUIRED_EVENT));
  return promise;
}
