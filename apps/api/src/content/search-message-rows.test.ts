import { expectLinearTime } from "@rakazo/contracts/test-timing";
import { describe, expect, it } from "vitest";
import type { MessageSearchRowResult } from "./search-message-rows.js";
import { searchMessageTextRows } from "./search-message-rows.js";

function linkUrls(results: MessageSearchRowResult): string[] {
  return results.candidates.flatMap((candidate) =>
    candidate.kind === "link" ? [candidate.url] : [],
  );
}

describe("searchMessageTextRows", () => {
  it("keeps empty candidates and the fallback flag for empty queries and empty rows", () => {
    expect(searchMessageTextRows("", [])).toEqual([]);
    expect(searchMessageTextRows("", [["Hello https://example.test"]])).toEqual([
      { candidates: [], needsSerializedFallback: true },
    ]);
    expect(searchMessageTextRows("hello", [])).toEqual([]);
    expect(searchMessageTextRows("hello", [[], []])).toEqual([
      { candidates: [], needsSerializedFallback: true },
      { candidates: [], needsSerializedFallback: true },
    ]);
  });

  it("preserves row order, duplicate rows, and duplicate text blocks", () => {
    const results = searchMessageTextRows("report", [
      ["report"],
      ["report"],
      [],
      ["report", "report"],
    ]);
    expect(results).toHaveLength(4);
    expect(results[0]).toEqual(results[1]);
    expect(results[2]).toEqual({ candidates: [], needsSerializedFallback: true });
    expect(results[3]).toEqual({
      candidates: [
        { kind: "message", snippet: "report" },
        { kind: "message", snippet: "report" },
      ],
      needsSerializedFallback: false,
    });
  });

  it("pushes a message candidate before the links from the same block", () => {
    const [row] = searchMessageTextRows("report", [["report https://example.test/report"]]);
    expect(row?.candidates).toEqual([
      { kind: "message", snippet: "report https://example.test/report" },
      {
        kind: "link",
        url: "https://example.test/report",
        snippet: "report https://example.test/report",
      },
    ]);
    expect(row?.needsSerializedFallback).toBe(false);
  });

  it("keeps the serialized fallback flag when only links match", () => {
    // Greek final sigma: the URL's lowercasing ends in ς, while the whole text's
    // lowercasing sees the following case-ignorable apostrophe and keeps σ.
    const [row] = searchMessageTextRows("ς", [["https://example.test/ΟΣ'x"]]);
    expect(row).toEqual({
      candidates: [
        {
          kind: "link",
          url: "https://example.test/ΟΣ",
          snippet: "https://example.test/ΟΣ'x",
        },
      ],
      needsSerializedFallback: true,
    });
  });

  it.each([
    ["**https://example.test/a**", ["https://example.test/a"]],
    ["\\*https://example.test/b\\*", ["https://example.test/b\\*"]],
    ["`https://example.test/c`", ["https://example.test/c"]],
    ["http://[2001:db8::1]/path", ["http://[2001:db8::1]/path"]],
    ["https://example.test/a_(b)", ["https://example.test/a_(b)"]],
    ["https://example.test/a_[b]", ["https://example.test/a_[b]"]],
    ["https://example.test/a。b", ["https://example.test/a"]],
    ["O’Connor https://example.test/O’Connor", ["https://example.test/O’Connor"]],
    ["‘https://example.test/x’", ["https://example.test/x"]],
    ["see https://one.test and https://two.test.", ["https://one.test", "https://two.test"]],
  ])("extracts the link candidates from %s", (text, urls) => {
    const [row] = searchMessageTextRows("http", [[text]]);
    expect(row && linkUrls(row)).toEqual(urls);
  });

  it("keeps duplicate links from separate text blocks", () => {
    const results = searchMessageTextRows("https", [
      ["https://example.test/a", "https://example.test/a"],
    ]);
    expect(linkUrls(results[0]!)).toEqual(["https://example.test/a", "https://example.test/a"]);
  });

  it("matches Unicode case folds using the whole string", () => {
    expect(searchMessageTextRows("i̇stanbul", [["İSTANBUL quarterly"]])).toEqual([
      {
        candidates: [{ kind: "message", snippet: "İSTANBUL quarterly" }],
        needsSerializedFallback: false,
      },
    ]);
    expect(searchMessageTextRows("σίσυφος", [["ΣΊΣΥΦΟΣ report"]])).toEqual([
      {
        candidates: [{ kind: "message", snippet: "ΣΊΣΥΦΟΣ report" }],
        needsSerializedFallback: false,
      },
    ]);
    expect(searchMessageTextRows("report", [["😀 report 😀"]])).toEqual([
      {
        candidates: [{ kind: "message", snippet: "😀 report 😀" }],
        needsSerializedFallback: false,
      },
    ]);
    expect(searchMessageTextRows("e\u0301", [["e\u0301 report e\u0301"]])).toEqual([
      {
        candidates: [{ kind: "message", snippet: "e\u0301 report e\u0301" }],
        needsSerializedFallback: false,
      },
    ]);
  });

  it("maps a lowercase expansion back to the original snippet offset", () => {
    expect(searchMessageTextRows("stanbul", [["İstanbul quarterly"]])).toEqual([
      {
        candidates: [{ kind: "message", snippet: "İstanbul quarterly" }],
        needsSerializedFallback: false,
      },
    ]);
  });

  it("keeps snippet boundaries on UTF-16 surrogate pairs", () => {
    const leading = `ab${"😀".repeat(20)} report`;
    expect(searchMessageTextRows("report", [[leading]])[0]?.candidates).toEqual([
      { kind: "message", snippet: `…${"😀".repeat(20)} report` },
    ]);

    const trailing = `report ${"a".repeat(112)}😀rest`;
    expect(searchMessageTextRows("report", [[trailing]])[0]?.candidates).toEqual([
      { kind: "message", snippet: `report ${"a".repeat(112)}…` },
    ]);
  });

  it("scans 50,000 adjacent wrapped links in linear time", () => {
    const text = "**https://example.test/a**".repeat(50_000);
    expectLinearTime(() => {
      const [row] = searchMessageTextRows("example.test", [[text]]);
      expect(row?.candidates[0]?.kind).toBe("message");
      expect(row?.needsSerializedFallback).toBe(false);
    });
  });

  it.each([0, 1, 20, 100, 200])("projects a batch of %i rows", (count) => {
    const rows = Array.from({ length: count }, (_, index) =>
      index % 3 === 0
        ? [`report ${index}`]
        : index % 3 === 1
          ? [`https://example.test/${index}`]
          : [],
    );
    const results = searchMessageTextRows("report", rows);
    expect(results).toHaveLength(count);
    results.forEach((result, index) => {
      if (index % 3 === 0) {
        expect(result).toEqual({
          candidates: [{ kind: "message", snippet: `report ${index}` }],
          needsSerializedFallback: false,
        });
        return;
      }
      expect(result).toEqual({ candidates: [], needsSerializedFallback: true });
    });
  });
});
