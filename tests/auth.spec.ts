import { test, expect } from '@playwright/test';

test.describe('FF2K Authentication & User Session', () => {
  test('rejects invalid credentials with error message', async ({ page }) => {
    await page.goto('/login');

    await page.fill('#email_or_username', 'nonexistent_user');
    await page.fill('#password', 'WrongPassword123!');
    await page.click('button[type="submit"]');

    // Should stay on /login and display error alert
    await expect(page).toHaveURL(/\/login/);
    await expect(page.locator('.alert-danger')).toBeVisible();
  });

  test('successful login, profile navigation, and logout lifecycle', async ({ page }) => {
    await page.goto('/login');

    // Fill valid seed credentials
    await page.fill('#email_or_username', 'reader1');
    await page.fill('#password', 'Password123!');
    await page.click('button[type="submit"]');

    // Should redirect to works or home
    await expect(page).toHaveURL(/\/(works)?$/);

    // Header should now display user menu button with reader1
    const userMenuBtn = page.locator('.user-menu-btn');
    await expect(userMenuBtn).toBeVisible();
    await expect(userMenuBtn).toContainText('reader1');

    // Navigate to profile
    await page.goto('/profile');
    await expect(page).toHaveTitle(/Profile - FF2K/);
    await expect(page.locator('h1, h2', { hasText: 'reader1' })).toBeVisible();

    // Settings tab displays email verification badge and Connected Accounts panel
    await page.goto('/profile?tab=settings');
    await expect(page.getByText('Connected Accounts')).toBeVisible();

    // Log out
    await page.goto('/logout');
    await expect(page).toHaveURL('/');

    // Guest login link should be visible again
    await expect(page.locator('header .nav-links a[href="/login"]')).toBeVisible();
  });

  test('forgot password flow renders cleanly', async ({ page }) => {
    await page.goto('/login');
    await page.click('a[href="/forgot-password"]');
    await expect(page).toHaveURL(/\/forgot-password/);
    const uniqueEmail = `reset-${Date.now()}-${Math.random().toString(36).slice(2, 8)}@example.com`;
    await page.fill('#email', uniqueEmail);
    await page.click('button[type="submit"]');
    await expect(page.locator('.alert-success')).toBeVisible();
  });
});
