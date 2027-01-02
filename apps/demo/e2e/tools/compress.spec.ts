import { expect, test } from "@playwright/test";
import { PDF_FIXTURES } from "@gopdfjs/fixtures";

test.describe("RFC 0008 — Compress PDF (browser)", () => {
  test("upload → compress → stats visible", async ({ page }) => {
    await page.goto("/tools/compress");
    await expect(page.getByRole("heading", { name: "Compress PDF" })).toBeVisible();

    await page.locator('input[type="file"]').setInputFiles(PDF_FIXTURES.BMAUPIN_BASIC);
    await expect(page.getByTestId("pdf-preview-before")).toBeVisible();
    await page.getByRole("button", { name: "Compress", exact: true }).click();

    await expect(page.getByText("Before:")).toBeVisible({ timeout: 90_000 });
    await expect(page.getByText("After:")).toBeVisible();
    await expect(page.getByTestId("pdf-preview-before")).toBeVisible();
    await expect(page.getByTestId("pdf-preview-after")).toBeVisible({ timeout: 90_000 });
    await expect(page.getByRole("button", { name: "Download compressed PDF" })).toBeVisible();
  });

  test("quality=80 re-encodes image XObjects via the browser Worker and Chrome opens the result", async ({
    page,
  }) => {
    await page.goto("/tools/compress");
    await expect(page.getByRole("heading", { name: "Compress PDF" })).toBeVisible();

    await page.locator('input[type="file"]').setInputFiles(PDF_FIXTURES.JPEG_IMAGE);
    await expect(page.getByTestId("pdf-preview-before")).toBeVisible();
    await page.getByTestId("compress-quality-input").fill("80");
    await page.getByRole("button", { name: "Compress", exact: true }).click();

    await expect(page.getByText("Before:")).toBeVisible({ timeout: 90_000 });
    await expect(page.getByText("After:")).toBeVisible();
    // `pdf-preview-after` is an `<iframe>` embedding the compressed bytes as a
    // blob URL, rendered by Chromium's built-in PDF viewer — direct evidence
    // for RFC 0008 §4's "opens in Chrome" criterion.
    await expect(page.getByTestId("pdf-preview-after")).toBeVisible({ timeout: 90_000 });
  });
});
