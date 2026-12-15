import { describe, expect, it } from "vitest";
import { toApiError } from "./errors";

describe("toApiError", () => {
  it("passes through backend {code, message}", () => {
    expect(toApiError({ code: "plan_changed", message: "m" })).toEqual({
      code: "plan_changed",
      message: "m",
    });
  });

  it("wraps strings and Errors as code 'error'", () => {
    expect(toApiError("boom")).toEqual({ code: "error", message: "boom" });
    expect(toApiError(new Error("x"))).toEqual({ code: "error", message: "x" });
  });
});
