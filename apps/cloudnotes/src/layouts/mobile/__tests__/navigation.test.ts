import { describe, expect, it } from "vitest";
import { PageTrail, swipeDirection } from "../navigation";

describe("mobile navigation", () => {
  it("supports repeated visits, home, forward, and replacing the forward branch", () => {
    const trail = new PageTrail();
    const move = (delta: number) => {
      const next = trail.find(trail.position + delta, () => true);
      if (!next) return;
      trail.position = next.position;
      expect(trail.visit(next.id)).toBe(false);
      return next.id;
    };
    expect(move(-1)).toBeUndefined();
    trail.visit("a");
    trail.visit("b");
    trail.visit("a");
    expect(move(-1)).toBe("b");
    expect(move(-1)).toBe("a");
    expect(move(-1)).toBeNull();
    expect(move(1)).toBe("a");
    expect(move(1)).toBe("b");
    trail.visit("c");
    expect(move(1)).toBeUndefined();
    expect(move(-1)).toBe("b");
  });

  it("skips deleted tabs and duplicate destinations", () => {
    const trail = new PageTrail();
    trail.visit("a");
    trail.visit("removed");
    trail.visit("a");
    expect(trail.find(2, id => id !== "removed")).toEqual({ id: null, position: 0 });
  });

  it("bounds memory and keeps navigation working when an old entry is evicted", () => {
    const trail = new PageTrail();
    for (let i = 1; i <= 150; i++) trail.visit(String(i));
    expect(trail.find(50, () => true)).toBeUndefined();
    expect(trail.find(149, () => true)?.id).toBe("149");
  });

  it("only navigates for decisive horizontal swipes", () => {
    expect(swipeDirection(100, 4, 150)).toBe(-1);
    expect(swipeDirection(-110, 24, 330)).toBe(1);
    expect(swipeDirection(35, 4, 120)).toBeUndefined();
    expect(swipeDirection(75, 92, 260)).toBeUndefined();
    expect(swipeDirection(100, 4, 980)).toBeUndefined();
  });
});
