import { test, expect } from '@playwright/test';

test.describe('FF2K Navigation & Static Pages', () => {
  test('home page loads with branding and navigation', async ({ page }) => {
    await page.goto('/');

    // Verify page title
    await expect(page).toHaveTitle(/FF2K/);

    // Verify header brand and navigation links
    const brand = page.locator('header a', { hasText: 'FF2K' });
    await expect(brand).toBeVisible();

    const searchLink = page.locator('header .nav-links a[href="/search"]');
    await expect(searchLink).toBeVisible();
    await expect(searchLink).toHaveText('Search');

    const fandomsLink = page.locator('header .nav-links a[href="/fandoms"]');
    await expect(fandomsLink).toBeVisible();

    // Verify home discovery sort tabs (without search box on home)
    await expect(page.locator('input[name="q"]')).toHaveCount(0);
    await expect(page.locator('.home-feed-bar a', { hasText: 'Date Updated' })).toBeVisible();
    await expect(page.locator('.home-feed-bar a', { hasText: 'Highest Rated' })).toBeVisible();
    await expect(page.locator('.home-feed-bar a', { hasText: 'Most Popular' })).toBeVisible();
    await expect(page.locator('.home-feed-bar a', { hasText: 'Most Read' })).toBeVisible();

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
    await expect(page.locator('footer a[href="/age-de.xml"]')).toHaveCount(0);

    const ageDeResp = await page.request.get('/age-de.xml');
    expect(ageDeResp.status()).toBe(404);
  });
});
