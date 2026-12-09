import { useEffect, useRef, useState } from "react";

/** Index just past the last sentence terminator at or after `from`, or `from` if there is none.
 * A period closes a sentence only when whitespace or the end of the buffer follows it, so the
 * decimal point in `$125.50` is never mistaken for one — money is most of what this app streams. */
function lastSentenceBoundary(text: string, from: number): number {
  for (let i = text.length - 1; i >= from; i--) {
    const char = text[i];
    if (char === "\n") return i + 1;
    if (char !== "." && char !== "!" && char !== "?") continue;
    const next = text[i + 1];
    if (next === undefined || /\s/.test(next)) return i + 1;
  }
  return from;
}

// Streaming is NOT a plain live region. The text renders token-by-token on screen, but assistive
// tech is only given whole sentences — a live region bound to the raw stream announces every DOM
// mutation, so a single reply becomes a firehose of partial words.
export function useSentenceAnnouncement(content: string, active: boolean, streaming: boolean) {
  const [announcement, setAnnouncement] = useState("");
  const cursorRef = useRef(0);

  useEffect(() => {
    if (!active) return;
    if (content.length < cursorRef.current) cursorRef.current = 0;

    if (streaming) {
      const boundary = lastSentenceBoundary(content, cursorRef.current);
      if (boundary > cursorRef.current) {
        const next = content.slice(cursorRef.current, boundary).trim();
        cursorRef.current = boundary;
        if (next !== "") setAnnouncement(next);
      }
      return;
    }

    if (cursorRef.current < content.length) {
      const next = content.slice(cursorRef.current).trim();
      cursorRef.current = content.length;
      if (next !== "") setAnnouncement(next);
    }
  }, [content, active, streaming]);

  return announcement;
}
