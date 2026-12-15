import type { ApiError } from "./bindings/ApiError";

export type { ApiError } from "./bindings/ApiError";

/** Normalizes anything a command can reject with into `{code, message}`. */
export function toApiError(e: unknown): ApiError {
  if (e && typeof e === "object") {
    const { code, message } = e as Record<string, unknown>;
    if (typeof code === "string" && typeof message === "string") {
      return { code, message };
    }
  }
  return { code: "error", message: e instanceof Error ? e.message : String(e) };
}
