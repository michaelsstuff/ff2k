import { test, expect } from '@playwright/test';

test.describe('FF2K Works Discovery & Reading', () => {
  test('browse works page lists seeded stories and sorting tabs', async ({ page }) => {
    await page.goto('/works');

    await expect(page).toHaveTitle(/Search & Browse Works - FF2K/);

    // Verify search input
    const searchInput = page.locator('input[name="q"]');
    await expect(searchInput).toBeVisible();

    // Verify sorting tabs
    await expect(page.locator('a', { hasText: 'Date Updated' })).toBeVisible();
    await expect(page.locator('a', { hasText: 'Highest Rated' })).toBeVisible();
    await expect(page.locator('a', { hasText: 'Most Popular' })).toBeVisible();
    await expect(page.locator('a', { hasText: 'Most Read' })).toBeVisible();

    // Verify at least one story card is displayed
    const firstStoryCard = page.locator('.work-card').first();
    await expect(firstStoryCard).toBeVisible();
  });

  test('search filter by keyword returns matching works', async ({ page }) => {
    await page.goto('/works');

    const searchInput = page.locator('input[name="q"]');
    await searchInput.fill('Force');
    await page.locator('button[type="submit"]', { hasText: 'Search' }).click();

    // URL should contain search parameter
    await expect(page).toHaveURL(/\/works\?.*q=Force/);

    // Results should contain Echoes of the Force
    await expect(page.locator('.work-card h3', { hasText: 'Echoes of the Force' })).toBeVisible();
  });

  test('navigate from works list into story detail and chapter reader', async ({ page }) => {
    await page.goto('/works');

    // Click on Echoes of the Force
    const storyLink = page.locator('.work-card h3 a', { hasText: 'Echoes of the Force' });
    await storyLink.click();

    // Verify work detail page
    await expect(page).toHaveURL(/\/works\/echoes-of-the-force/);
    await expect(page.locator('h1', { hasText: 'Echoes of the Force' })).toBeVisible();

    // Check chapters list
    const chapterLink = page.locator('a[href*="/chapters/1"]').first();
    await expect(chapterLink).toBeVisible();

    // Click into Chapter 1
    await chapterLink.click();

    // Verify chapter reader view
    await expect(page).toHaveURL(/\/works\/echoes-of-the-force\/chapters\/1/);
    await expect(page.locator('.reading-container')).toBeVisible();
  });
});
