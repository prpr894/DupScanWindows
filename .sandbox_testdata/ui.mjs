import { chromium } from 'playwright-core'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createServer } from 'node:net'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import fs from 'node:fs/promises'
import assert from 'node:assert/strict'
import { setTimeout as delay } from 'node:timers/promises'

export const sandbox = path.dirname(fileURLToPath(import.meta.url))
const root = path.dirname(sandbox)
const packaged = process.env.DUPSCAN_TEST_PACKAGE
if (packaged) assert.match(packaged, /^package-[a-f0-9]{32}$/)
const exe = packaged
  ? path.join(sandbox, packaged, 'dupscan.exe')
  : path.join(root, 'src-tauri', 'target', 'release', 'dupscan.exe')
const screenshots = path.join(sandbox, 'screenshots')
export const where = (...parts) => path.join(sandbox, ...parts)
export async function desktop(test, { video = false } = {}) {
  assert.equal(path.basename(sandbox), '.sandbox_testdata')
  assert.equal(await fs.realpath(sandbox), sandbox)
  await fs.mkdir(screenshots, { recursive: true })
  await fs.access(exe)
  if (packaged) assert.equal(await fs.realpath(exe), exe)
  const socket = createServer().listen(0, '127.0.0.1')
  await once(socket, 'listening')
  const { port } = socket.address()
  socket.close()
  const env = {
    ...process.env,
    DUPSCAN_SANDBOX: sandbox,
    WEBVIEW2_USER_DATA_FOLDER: where('desktop-data', 'WebView2'),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
      '--remote-debugging-address=127.0.0.1 --remote-debugging-port=' +
      port +
      ' --disable-background-networking',
    TEMP: where('tmp'),
    TMP: where('tmp'),
  }
  const key = Object.keys(env).find((k) => k.toUpperCase() === 'PATH')
  env[key] = video ? where('bin') : where('empty-path')
  const app = spawn(exe, [], { cwd: sandbox, env, windowsHide: true, stdio: 'inherit' })
  const errors = []
  let browser, page
  try {
    const url = 'http://127.0.0.1:' + port
    for (let i = 0; i < 160; i++) {
      assert.equal(app.exitCode, null, 'DupScan exited before initialization')
      try {
        if ((await fetch(url + '/json/version')).ok) break
      } catch {}
      await delay(120)
    }
    browser = await chromium.connectOverCDP(url, { timeout: 12000 })
    const context = browser.contexts()[0]
    page = context.pages()[0] ?? (await context.waitForEvent('page', { timeout: 10000 }))
    page.setDefaultTimeout(12000)
    page.on('pageerror', (e) => {
      errors.push(String(e))
      console.error(e)
    })
    page.on('console', (m) => {
      if (m.type() === 'error') {
        errors.push(m.text())
        console.error(m.text())
      }
    })
    await page.getByRole('heading', { name: '扫描概览' }).waitFor()
    console.log(
      'Desktop ready',
      await page.title(),
      page.url(),
      await page.evaluate(() => [innerWidth, innerHeight]),
    )
    const shot = async (name) => {
      await page.waitForTimeout(150)
      await page.screenshot({ path: path.join(screenshots, name + '.png'), scale: 'css' })
    }
    const btn = (name) => page.getByRole('button', { name, exact: true })
    await test({ page, btn, shot })
    assert.deepEqual(errors, [])
    console.log('WebView2 checks passed without errors.')
  } catch (e) {
    if (page) {
      console.log(
        'UI state:',
        (
          await page
            .locator('body')
            .innerText()
            .catch(() => '')
        ).slice(0, 1400),
      )
      await page.screenshot({ path: path.join(screenshots, 'failure.png'), timeout: 5000 }).catch(() => {})
    }
    throw e
  } finally {
    if (browser) await browser.close().catch(() => {})
    if (app.exitCode === null) app.kill()
    if (app.exitCode === null) await Promise.race([once(app, 'exit'), delay(2500)])
  }
}
