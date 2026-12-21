import { describe, expect, it } from "vitest";
import {
  getSymbolCategories,
  parseRecentSymbols,
  pushRecentSymbol,
  searchSymbols,
} from "./symbolData";

describe("getSymbolCategories", () => {
  it("builds every QuickClipboard category with symbols", () => {
    const categories = getSymbolCategories();
    expect(categories.map((c) => c.id)).toEqual([
      "punctuation", "arrows", "math", "currency", "geometric",
      "box", "misc", "technical", "letterlike", "numbers",
    ]);
    for (const category of categories) {
      expect(category.symbols.length).toBeGreaterThan(0);
    }
    const arrows = categories.find((c) => c.id === "arrows");
    expect(arrows?.symbols).toContain("→");
  });
});

describe("searchSymbols", () => {
  const labels = { arrows: "箭头", math: "数学" };

  it("finds a symbol by the character itself", () => {
    expect(searchSymbols("→", labels)).toContain("→");
  });

  it("finds a whole category by its label", () => {
    const results = searchSymbols("箭头", labels);
    expect(results).toContain("→");
    expect(results.length).toBeGreaterThan(10);
  });

  it("returns nothing for an empty or unmatched query", () => {
    expect(searchSymbols("", labels)).toEqual([]);
    expect(searchSymbols("不存在的分类xyz", labels)).toEqual([]);
  });
});

describe("recent symbols", () => {
  it("moves a reused symbol to the front without duplicates", () => {
    expect(pushRecentSymbol(["→", "★"], "★")).toEqual(["★", "→"]);
  });

  it("parses stored JSON defensively", () => {
    expect(parseRecentSymbols('["→", 1, "★"]')).toEqual(["→", "★"]);
    expect(parseRecentSymbols("not json")).toEqual([]);
    expect(parseRecentSymbols(undefined)).toEqual([]);
  });
});
