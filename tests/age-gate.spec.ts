import { test, expect } from '@playwright/test';

test.describe('FF2K Age-Gating & Compliance', () => {
  test('unverified guest can access General Audiences content freely', async ({ page }) => {
    const response = await page.goto('/works/echoes-of-the-force');

    expect(response?.status()).toBe(200);
    await expect(page.locator('h1', { hasText: 'Echoes of the Force' })).toBeVisible();
    await expect(page.locator('text=General Audiences')).toBeVisible();
  });

  test('unverified guest is blocked with 403 on Mature content', async ({ page }) => {
    const response = await page.goto('/works/midnight-in-gotham');

    expect(response?.status()).toBe(403);
    await expect(page.locator('h1', { hasText: '403' })).toBeVisible();
    await expect(
      page.locator('text=Age verification is required to view this adult content')
    ).toBeVisible();
  });

  test('verified 18+ user can access Mature content after login', async ({ page }) => {
    // 1. Log in as 18+ verified reader (reader1)
    await page.goto('/login');
    await page.fill('#email_or_username', 'reader1');
    await page.fill('#password', 'Password123!');
    await page.click('button[type="submit"]');

    // 2. Now visit the Mature story
    const response = await page.goto('/works/midnight-in-gotham');

    expect(response?.status()).toBe(200);
    await expect(page.locator('h1', { hasText: 'Midnight in Gotham' })).toBeVisible();
    await expect(page.locator('.reading-container')).toBeVisible();
  });
});
