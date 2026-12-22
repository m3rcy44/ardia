import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const src = new URL("../", import.meta.url);
const read = (path: string) => readFileSync(new URL(path, src), "utf8");

test("Downloads moves the visitor's platform to the front of the list itself", () => {
  const page = read("pages/downloads.astro");
  const list = page.slice(page.indexOf('<ul class="platforms"'), page.indexOf('id="platforms-end"'));
  const script = /<\/ul>\s*<script is:inline>([\s\S]*?)<\/script>/.exec(list)?.[1];
  assert.ok(script, "the reorder script runs before the first paint is released at #platforms-end");
  const published = [...list.matchAll(/data-platform="(\w+)"/g)].flatMap(match => match[1] ?? []);
  assert.deepEqual(published, ["mac", "windows", "linux", "ios", "android"]);
  const orderFor = (os: string) => {
    const cards = [...published];
    new Function("document", script)({
      documentElement: { dataset: { os } },
      querySelector: () => ({
        querySelector: (selector: string) => cards.find(card => selector === `[data-platform="${card}"]`) ?? null,
        prepend: (card: string) => cards.unshift(...cards.splice(cards.indexOf(card), 1)),
      }),
    });
    return cards;
  };
  for (const os of published) assert.deepEqual(orderFor(os), [os, ...published.filter(card => card !== os)]);
  for (const os of ["chromeos", "other"]) assert.deepEqual(orderFor(os), published);
});

test("CSS never shows controls in a different order than Tab and screen readers reach them", () => {
  const reordered = readdirSync(src, { recursive: true, encoding: "utf8" })
    .filter(path => /\.(astro|css)$/.test(path))
    .flatMap(path =>
      [...read(path).matchAll(/(?<![-\w])(?:order\s*:\s*(?!0\s*[;}])[^;}]+|flex-(?:direction|flow)\s*:[^;}]*-reverse)/g)].map(
        match => `${path.replaceAll("\\", "/")} ${match[0]}`,
      ),
    );
  assert.deepEqual(reordered, ["pages/release-notes/[version].astro order: 3"]);
});
