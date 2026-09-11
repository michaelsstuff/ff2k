import { test, expect } from '@playwright/test';

test.describe('FF2K Navigation & Static Pages', () => {
  test('home page loads with branding and navigation', async ({ page }) => {
    await page.goto('/');

    // Verify page title
    await expect(page).toHaveTitle(/FF2K/);

    // Verify header brand and navigation links
    const brand = page.locator('header a', { hasText: 'FF2K' });
    await expect(brand).toBeVisible();

    const worksLink = page.locator('header .nav-links a[href="/works"]');
    await expect(worksLink).toBeVisible();

    const fandomsLink = page.locator('header .nav-links a[href="/fandoms"]');
    await expect(fandomsLink).toBeVisible();

    // Verify guest action buttons
    await expect(page.locator('header .nav-links a[href="/login"]')).toBeVisible();
    await expect(page.locator('header .nav-links a[href="/register"]')).toBeVisible();
  });

  test('fandoms page displays catalog', async ({ page }) => {
    await page.goto('/fandoms');

    await expect(page).toHaveTitle(/Browse Fandoms - FF2K/);
    await expect(page.locator('h2', { hasText: 'Browse Fandoms' })).toBeVisible();

    // Verify fandom cards exist
    const fandomCards = page.locator('.card h3 a');
    await expect(fandomCards.first()).toBeVisible();
  });

  test('footer contains legal and compliance links', async ({ page }) => {
    await page.goto('/');

    await expect(page.locator('footer a[href="/legal/privacy"]')).toBeVisible();
    await expect(page.locator('footer a[href="/legal/tos"]')).toBeVisible();
    await expect(page.locator('footer a[href="/docs"]')).toBeVisible();
    await expect(page.locator('footer a[href="/age-de.xml"]')).toBeVisible();
  });
});
