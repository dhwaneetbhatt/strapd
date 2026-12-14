import { readFile } from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { expect, test } from "@playwright/test";

test("Guard preserves trailing blank lines and the caret in a plaintext-only editor", async ({
  page,
}) => {
  const source = await readFile(
    new URL("../../extension/src/insert.ts", import.meta.url),
    "utf8",
  );
  await page.setContent(
    '<div contenteditable="plaintext-only" style="line-height: 20px"></div>',
  );
  const editor = page.locator("[contenteditable]");
  await editor.focus();
  await page.addScriptTag({
    type: "module",
    content: `${stripTypeScriptTypes(source)}\ninsertText(document.querySelector('[contenteditable]'), 'last\\n\\n');`,
  });

  await expect.poll(async () => (await editor.boundingBox())?.height).toBe(60);
  await page.keyboard.type("x");
  expect(await editor.innerText()).toBe("last\n\nx");
});
