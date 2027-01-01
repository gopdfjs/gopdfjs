import { expect, test } from "@playwright/test";
import { PDF_FIXTURES } from "@gopdfjs/fixtures";

test.describe("RFC 0020 — OCR PDF (browser)", () => {
  test("upload → ocr → recognized text visible", async ({ page }) => {
    test.setTimeout(180_000);

    await page.goto("/tools/ocr");
    await expect(page.getByRole("heading", { name: "OCR PDF", exact: true })).toBeVisible();
    await expect(page.getByTestId("tool-ocr-lang")).toHaveValue("eng");

    await page.locator('input[type="file"]').first().setInputFiles(PDF_FIXTURES.BMAUPIN_BASIC);
    await expect(page.getByText("PDF loaded")).toBeVisible();
    await page.getByTestId("tool-run").click();

    await expect(
      page.locator('[data-testid="tool-success"], [data-testid="tool-error"]'),
    ).toBeVisible({ timeout: 180_000 });
    await expect(page.getByTestId("tool-error")).toHaveCount(0);
    await expect(page.getByTestId("tool-success")).toBeVisible();
    await expect(page.getByTestId("tool-text-output")).toBeVisible({ timeout: 180_000 });
    await expect(page.getByTestId("tool-text-output")).toContainText(/hello\s+world/i);
  });
});
