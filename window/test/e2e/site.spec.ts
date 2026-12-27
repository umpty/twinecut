import { globSync } from 'node:fs';
import { pretend, start } from './host.ts';
import { expect, expectAccessible, expectFits, test } from './site.ts';

const controls = 'a[href], button, input, select, textarea, summary, [tabindex]';

for (const file of globSync('**/*.html', { cwd: 'dist' })) {
  test(`${file} is accessible`, async ({ page }) => {
    await pretend(page, start);
    await page.goto(file);
    await expectAccessible(page);
  });

  test(`${file} fits a narrow screen`, async ({ page }) => {
    await pretend(page, start);
    await page.goto(file);
    await expectFits(page);
  });

  test(`${file} shows where the focus is`, async ({ page }) => {
    await pretend(page, start);
    await page.goto(file);
    await page.keyboard.press('Tab');
    for (const control of await page.locator(controls).filter({ visible: true }).all()) {
      await control.focus();
      await expect(control).not.toHaveCSS('outline-style', 'none');
    }
  });
}
