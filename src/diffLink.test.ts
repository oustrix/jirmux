import { describe, expect, it } from "vitest";
import { fileOf } from "./diffLink";

describe("fileOf", () => {
  const api = { dir: "api", path: "/wt/A-1/api", repo: "/src/api" };
  const test = { dir: "api-test", path: "/wt/A-1/api-test", repo: "/src/api" };
  const find = (file: string) => fileOf(file, [api, test]);

  it("finds the repository of a file", () => {
    expect(find("api/b/c.go")).toEqual({ repo: api, path: "b/c.go" });
    expect(find("api-test/c.go")).toEqual({ repo: test, path: "c.go" });
    expect(find("/wt/A-1/api-test/c.go")).toEqual({ repo: test, path: "c.go" });
  });

  it("has none for a file outside of them", () => {
    expect(find("notes.md")).toBeNull();
    expect(find("/src/api/c.go")).toBeNull();
  });
});
