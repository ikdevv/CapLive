import { describe, expect, it } from "vitest";
import { captionReducer, initialState, MAX_LINES } from "./captionState";

describe("captionReducer", () => {
  it("replaces the provisional text when a final line arrives", () => {
    let state = captionReducer(initialState, { type: "partial", partial: { stable: "hello", tentative: "wor" } });
    state = captionReducer(state, { type: "final", caption: { id: 1, text: "Hello world." } });
    expect(state.lines).toEqual([{ id: 1, text: "Hello world." }]);
    expect(state.partial).toEqual({ stable: "", tentative: "" });
  });

  it("does not re-render for an identical partial", () => {
    const state = captionReducer(initialState, { type: "partial", partial: { stable: "a", tentative: "b" } });
    expect(captionReducer(state, { type: "partial", partial: { stable: "a", tentative: "b" } })).toBe(state);
  });

  it("keeps memory bounded", () => {
    let state = initialState;
    for (let id = 1; id <= MAX_LINES + 20; id++) {
      state = captionReducer(state, { type: "final", caption: { id, text: `line ${id}` } });
    }
    expect(state.lines).toHaveLength(MAX_LINES);
    expect(state.lines[0].id).toBe(21);
  });

  it("keeps a capture error visible when clearing, and drops stale errors on start", () => {
    let state = captionReducer(initialState, { type: "status", status: { state: "error", message: "boom" } });
    expect(captionReducer(state, { type: "clear" }).error).toBe("boom");
    state = captionReducer(state, { type: "status", status: { state: "starting" } });
    expect(state.error).toBeNull();
  });
});
