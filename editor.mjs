// Use the Admin UI's own Vite and Playwright versions in the disposable tenant.
import { chromium, expect } from '@playwright/test'
import { createServer } from 'vite'

const server = await createServer({
  cacheDir: process.env.VITE_FIXTURE_CACHE,
  server: { host: '127.0.0.1', port: 0 },
})
await server.listen()
const browser = await chromium.launch({ headless: true })
try {
  const page = await browser.newPage({ viewport: { width: 1600, height: 980 } })
  // The signed-in editor keeps requests open. Wait for the flow nodes below.
  const open = id => page.goto(`${server.resolvedUrls.local[0]}flows/${id}`, { waitUntil: 'domcontentloaded' })
  await open(process.env.READ_FLOW)
  await page.getByLabel('Email', {exact: true}).fill(process.env.TEST_EMAIL)
  await page.getByLabel('Password', {exact: true}).fill(process.env.TEST_PASSWORD)
  await page.getByRole('button', {name: 'Sign in', exact: true}).click()
  for (const [id, label, origin, field, operation] of [
    ['page', 'Mastodon Read', 'read', 'maxId', 'Look up account'],
    ['reply', 'Mastodon Publish', 'write', 'parentId', 'Create status'],
  ]) {
    if (id === 'reply') await open(process.env.WRITE_FLOW)
    await page.locator('#app .rm-node').nth(2).waitFor()
    await page.locator('.rm-node').filter({ hasText: label }).last().locator('.node-tile').dblclick()
    await expect(page.locator('.config .field').first().locator('label')).toHaveAttribute('for', `${id}-credential`)
    const picker = page.locator(`#${id}-credential`)
    await expect(picker).toContainText(`${origin}.example.org`)
    await expect(page.locator(`#${id}-${field}`)).toBeVisible()
    await page.locator(`#${id}-operation`).press('Enter')
    await page.getByRole('option', {name: operation, exact: true}).click()
    await expect(page.locator(`#${id}-${field}`)).toHaveCount(0)
    await expect(picker).toContainText(`${origin}.example.org`)
  }
  console.log('Chromium: both pickers, field order and operation changes passed')
} finally {
  await browser.close()
  await server.close()
}
