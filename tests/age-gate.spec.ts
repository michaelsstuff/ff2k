import { test, expect } from '@playwright/test';

test.describe('FF2K Age-Gating & Compliance', () => {
  test('unverified guest can access General Audiences content without adult filter tags', async ({ page }) => {
    const response = await page.goto('/works/echoes-of-the-force');

    expect(response?.status()).toBe(200);
    expect(response?.headers()['rating']).toBeUndefined();
    await expect(page.locator('meta[name="rating"]')).toHaveCount(0);
    await expect(page.locator('h1', { hasText: 'Echoes of the Force' })).toBeVisible();
    await expect(page.locator('text=General Audiences')).toBeVisible();
  });

  test('unverified guest sees Age-Gate Interstitial with metadata and mature header on Mature content', async ({ page }) => {
    const response = await page.goto('/works/midnight-in-gotham');

    expect(response?.status()).toBe(403);
    expect(response?.headers()['rating']).toBe('mature');
    await expect(page.locator('meta[name="rating"]')).toHaveAttribute('content', 'mature');
    await expect(page.locator('h1', { hasText: 'Age Verification Required to Read' })).toBeVisible();
    // Metadata & summary remain visible, while chapter links are hidden
    await expect(page.locator('h2', { hasText: 'Midnight in Gotham' })).toBeVisible();
    await expect(page.locator('a[href*="/chapters/"]')).toHaveCount(0);
    await expect(page.locator('a[href^="/login?next="]', { hasText: 'Log in to Verify Age' })).toBeVisible();
  });

  test('unverified guest sees RTA-1577 metadata and Age-Gate Interstitial on Explicit content', async ({ page }) => {
    const response = await page.goto('/works/crimson-bonds-celestial-flames');

    expect(response?.status()).toBe(403);
    expect(response?.headers()['rating']).toBe('RTA-5042-1996-1400-1577-RTA');
    await expect(page.locator('meta[name="rating"]')).toHaveAttribute(
      'content',
      'RTA-5042-1996-1400-1577-RTA'
    );
    await expect(page.locator('h1', { hasText: 'Age Verification Required to Read' })).toBeVisible();
    await expect(page.locator('h2', { hasText: 'Crimson Bonds & Celestial Flames' })).toBeVisible();
    await expect(page.locator('a[href*="/chapters/"]')).toHaveCount(0);
  });

  test('under-18 user sees under-18 gate state without settings unlock CTA', async ({ page }) => {
    await page.goto('/login');
    await page.fill('#email_or_username', 'reader2');
    await page.fill('#password', 'Password123!');
    await page.click('button[type="submit"]');

    const response = await page.goto('/works/midnight-in-gotham');
    expect(response?.status()).toBe(403);
    const gateRegion = page.getByRole('region', { name: 'Age Verification Required to Read' });
    await expect(gateRegion).toContainText('registered as under 18');
    await expect(gateRegion.locator('a[href="/profile?tab=settings"]')).toHaveCount(0);
  });

  test('verified 18+ user can access Mature and Explicit content with accurate filter metadata', async ({ page }) => {
    // 1. Log in as 18+ verified reader (reader1)
    await page.goto('/login');
    await page.fill('#email_or_username', 'reader1');
    await page.fill('#password', 'Password123!');
    await page.click('button[type="submit"]');

    // 2. Visit Mature story
    const matureResp = await page.goto('/works/midnight-in-gotham');
    expect(matureResp?.status()).toBe(200);
    expect(matureResp?.headers()['rating']).toBe('mature');
    await expect(page.locator('meta[name="rating"]')).toHaveAttribute('content', 'mature');
    await expect(page.locator('h1', { hasText: 'Midnight in Gotham' })).toBeVisible();
    await expect(page.locator('.reading-container')).toBeVisible();

    // 3. Visit Explicit story
    const explicitResp = await page.goto('/works/crimson-bonds-celestial-flames');
    expect(explicitResp?.status()).toBe(200);
    expect(explicitResp?.headers()['rating']).toBe('RTA-5042-1996-1400-1577-RTA');
    await expect(page.locator('meta[name="rating"]')).toHaveAttribute(
      'content',
      'RTA-5042-1996-1400-1577-RTA'
    );
    await expect(page.locator('h1', { hasText: 'Crimson Bonds & Celestial Flames' })).toBeVisible();
  });
});
