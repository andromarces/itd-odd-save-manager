import { describe, expect, it } from "vite-plus/test";

import { getInvokeErrorMessage } from "./ui_utils";

describe("getInvokeErrorMessage", () => {
  it("returns the message for Error instances", () => {
    const message = getInvokeErrorMessage(new Error("boom"));
    expect(message).toBe("boom");
  });

  it("stringifies plain objects", () => {
    const message = getInvokeErrorMessage({ code: "E_INIT" });
    expect(message).toBe('{"code":"E_INIT"}');
  });

  it("returns strings as-is", () => {
    const message = getInvokeErrorMessage("simple error");
    expect(message).toBe("simple error");
  });
});
