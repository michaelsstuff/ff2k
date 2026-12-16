import { test, expect } from '@playwright/test';

test.describe('FF2K Hybrid Recommendation Engine & Transparency', () => {
  test('public transparency page explains signals, zero-GenAI guarantee, anonymous voting, and Shadow PMI status', async ({ page }) => {
    const response = await page.goto('/about/recommendations');
    expect(response?.status()).toBe(200);

    await expect(page.locator('h1', { hasText: 'How FF2K Recommendations Work' })).toBeVisible();
    await expect(page.locator('text=Zero Generative AI & Zero External APIs Guarantee')).toBeVisible();
    await expect(page.locator('text=How Anonymous Reader Vibe Voting Protects Your Privacy')).toBeVisible();
    await expect(page.locator('text=Shadow Mode — 0% Live Weight')).toBeVisible();
  });

  test('work detail renders More Like This with fandom & crossover HTMX pivots and explainable reasons', async ({ page }) => {
    const response = await page.goto('/works/echoes-of-the-force');
    expect(response?.status()).toBe(200);

    const recSection = page.locator('#more-like-this');
    await expect(recSection).toBeVisible();
    await expect(recSection.locator('a[href="/about/recommendations"]')).toBeVisible();
    await expect(recSection.locator('text=Why this:').first()).toBeVisible();

    // Switch HTMX tab to Crossovers Only -> should show Starlight Over Hogwarts (Star Wars x Harry Potter)
    await recSection.getByRole('button', { name: 'Crossovers Only' }).click();
    await expect(page.locator('#more-like-this').locator('text=Starlight Over Hogwarts')).toBeVisible();
  });

  test('logged-in reader sees For You tab with stale reading reminder and multi-cluster shelves, and can submit anonymous vibe vote once', async ({ page }) => {
    // 1. Log in as reader1 (18+ verified)
    await page.goto('/login');
    await page.fill('#email_or_username', 'reader1');
    await page.fill('#password', 'Password123!');
    await page.click('button[type="submit"]');
    await page.waitForURL('/');

    // 2. Open "✨ For You" 5th tab on Home
    await page.locator('a[href="/?sort=for_you"]').click();
    await expect(page.locator('text=Pick Up Where You Left Off')).toBeVisible();
    await expect(page.locator('text=Starlight Horizon')).toBeVisible();
    await expect(page.locator('text=Because you ').first()).toBeVisible();

    // 3. Submit optional anonymous vibe vote on a story
    await page.goto('/works/echoes-of-the-force');
    const vibeBox = page.locator('#vibe-vote-box');
    await expect(vibeBox).toBeVisible();

    const toggleBtn = vibeBox.locator('button', { hasText: 'Share how this story felt' });
    if (await toggleBtn.isVisible()) {
      await toggleBtn.click();
      await vibeBox.locator('label', { hasText: 'Cozy & Comforting' }).click();
      await vibeBox.getByRole('button', { name: 'Submit Anonymous Vibe' }).click();
      await expect(page.locator('#vibe-vote-box')).toContainText('anonymous impression was added');
    } else {
      await expect(vibeBox).toContainText('already shared an anonymous vibe impression');
    }
  });
});
