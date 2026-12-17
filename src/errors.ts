import type { ApiError } from "./bindings/ApiError";

export type { ApiError } from "./bindings/ApiError";

/** Normalizes anything a command can reject with into `{code, message, detail?}`. */
export function toApiError(e: unknown): ApiError {
  if (e && typeof e === "object") {
    const { code, message, detail } = e as Record<string, unknown>;
    if (typeof code === "string" && typeof message === "string") {
      return typeof detail === "string"
        ? { code, message, detail }
        : { code, message };
    }
  }
  return { code: "error", message: e instanceof Error ? e.message : String(e) };
}
