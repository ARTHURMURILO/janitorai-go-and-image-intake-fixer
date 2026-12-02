// Tampermonkey globals (granted in the userscript header). Declared so `tsc`
// can actually typecheck the project; eslint/runtime-agnostic.
declare function GM_getValue(key: string, defaultValue?: unknown): unknown;
declare function GM_setValue(key: string, value: unknown): void;
declare const GM_info: { script?: { version?: string } } | undefined;
declare function GM_xmlhttpRequest(details: {
  method: string;
  url: string;
  headers?: Record<string, string>;
  data?: string;
  timeout?: number;
  responseType?: string;
  onload?: (response: {
    status: number;
    responseText: string;
    responseHeaders: string;
    response?: ArrayBuffer;
    finalUrl?: string;
  }) => void;
  onerror?: (error: unknown) => void;
  ontimeout?: (error: unknown) => void;
}): void;
