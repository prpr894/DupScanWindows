import { desktop, where } from './ui.mjs'
import { strict as assert } from 'node:assert'
import path from 'node:path'
import fs from 'node:fs/promises'

const run = process.argv.slice(2)
const enabled = (name) => !run.length || run.includes(name)
const prepare = ({ btn, page }) => ({
  async folder(folder) {
    if (!(await page.locator('aside').count())) await btn('切换扫描设置').click()
    while (await page.locator('.root').count()) await page.locator('.root button').first().click()
    await btn('手动输入路径').click()
    await page.getByLabel('文件夹路径').fill(folder)
    await btn('添加路径').click()
    await page.locator('.root').first().waitFor()
    assert.ok(
      await page.locator('aside').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      'sidebar overflows',
    )
  },
  async scan() {
    await btn('开始扫描').click()
    await page.locator('.group-row').first().waitFor({ timeout: 45000 })
    assert.equal(await page.locator('.preview-error').count(), 0)
  },
  async mode(similar) {
    await page.locator('.mode').nth(Number(similar)).click()
  },
  async checkLayout() {
    const bad = await page
      .locator(
        '.app, main, .toolbar, .preview-card, .comparison, .topbar, .settings,.selection,.result-body,.pair,.metrics,.result-layout',
      )
      .evaluateAll((els) =>
        els
          .filter((el) => el.clientWidth + 2 < el.scrollWidth)
          .map((el) => [el.className, el.scrollWidth, el.clientWidth]),
      )
    assert.deepEqual(bad, [])
  },
})

if (enabled('exact') || enabled('media') || enabled('stress') || enabled('recycle'))
  await desktop(async (ctx) => {
    const { page, btn, shot } = ctx
    const { folder, scan, mode, checkLayout } = prepare(ctx)
    if (enabled('exact')) {
      await shot('home')
      await page.getByText('过滤与性能').click()
      await shot('settings')
      await btn('取消').click()
      await folder(where('cases', 'exact'))
      await scan()
      assert.equal(await page.locator('.group-row').count(), 2)
      await checkLayout()
      await shot('exact')
      await page.locator('.group-row').last().click()
      await shot('multi')
      await btn('扫描报告').click()
      await shot('report')
      await btn('关闭').click()
      await page.getByLabel('排序方式').selectOption('count')
      assert.equal(await page.locator('.group-row').first().getAttribute('data-group'), '1')
      await page.locator('.variants input').first().click()
      await page.locator('.variants input').nth(1).click()
      await page.locator('.variants input').last().click()
      await page.getByText('每组至少需要保留一个文件').waitFor()
      assert.equal(await page.locator('.variants input:checked').count(), 2)
      await btn('清空选择').click()
      await page.setViewportSize({ width: 920, height: 640 })
      await checkLayout()
      await shot('small')
      await page.setViewportSize({ width: 1260, height: 820 })
      console.log('Exact funnel, three-way preview, sort, survivor guard and layout verified')
    }
    if (enabled('media')) {
      await folder(where('cases', 'media'))
      await mode(true)
      await page.locator('.similar-settings .warning').waitFor()
      await scan()
      assert.equal(await page.locator('.group-row').count(), 3)
      await page.locator('.preview-area img').last().waitFor()
      await checkLayout()
      await shot('photos')
      await btn('下一份对比').click()
      await page.getByText('3 / 5', { exact: true }).waitFor()
      await btn('上一份对比').click()
      await page.getByText('2 / 5', { exact: true }).waitFor()
      await page.getByLabel('保留策略').selectOption('resolution')
      await btn('智能勾选').click()
      assert.equal(await page.locator('.selection b').first().textContent(), '8')
      await btn('清空选择').click()
      await page.getByLabel('文件类型').selectOption('text')
      await page.locator('.variant').filter({ hasText: 'd-edited.rs' }).locator('button').first().click()
      await page.locator('.added').first().waitFor()
      await page.getByText('相似度 95%', { exact: true }).waitFor()
      await shot('diff')
      await page.locator('.overview-heading button').click()
      await page
        .locator('.modal')
        .getByText(/未检测到 FFmpeg/)
        .waitFor()
      await btn('关闭').click()
      await page.setViewportSize({ width: 920, height: 640 })
      await checkLayout()
      await shot('small-text')
      await page.setViewportSize({ width: 1260, height: 820 })
      console.log('Photo previews, resolution choice, text diff and FFmpeg fallback verified')
    }
    if (enabled('stress')) {
      await folder(where('stress'))
      await mode(false)
      assert.equal(await page.locator('.group-row').count(), 0)
      await page.getByText('过滤与性能').click()
      await page.getByLabel('磁盘策略').selectOption('hdd')
      await btn('应用设置').click()
      await btn('开始扫描').click()
      await btn('暂停扫描').click()
      await btn('继续扫描').waitFor()
      await shot('pause')
      await btn('继续扫描').click()
      await btn('暂停扫描').waitFor()
      await btn('取消扫描').click()
      await page.getByRole('heading', { name: '扫描已取消' }).waitFor()
      const t = Date.now()
      await scan()
      const total = await page.locator('.list-label span').textContent()
      assert.equal(total.replaceAll(',', ''), '10020')
      const elapsed = Date.now() - t
      const stats = await page.locator('.group-rows').evaluate(async (el) => {
        let max = 0
        const frames = []
        let prev = performance.now()
        for (let i = 0; i <= 45; i++) {
          el.scrollTop = ((el.scrollHeight - el.clientHeight) * i) / 45
          await new Promise((resolve) => requestAnimationFrame(resolve))
          const now = performance.now()
          frames.push(now - prev)
          prev = now
          max = Math.max(max, el.querySelectorAll('.group-row').length)
        }
        frames.sort((a, b) => a - b)
        return {
          maxNodes: max,
          p95: Math.round(frames[Math.floor(0.95 * frames.length)]),
          scrollHeight: el.scrollHeight,
        }
      })
      assert.ok(stats.maxNodes > 0 && stats.maxNodes <= 34)
      await page.locator('.group-rows [data-group="10019"]').waitFor()
      await shot('stress')
      await btn('智能勾选').click()
      assert.equal((await page.locator('.selection b').first().textContent()).replaceAll(',', ''), '10020')
      await btn('清空选择').click()
      await page.getByPlaceholder('搜索文件名或路径').fill('10019-copy')
      await page.locator('.list-label span').filter({ hasText: /^1$/ }).waitFor()
      await btn('智能勾选').click()
      assert.equal(await page.locator('.selection b').first().textContent(), '1')
      await btn('清空选择').click()
      const data = { groups: 10020, elapsed, ...stats }
      console.log('Pause, resume, cancel, virtualization, search and selection verified', data)
      await fs.writeFile(where('virtualization.json'), JSON.stringify(data, null, 2))
    }
    if (enabled('recycle')) {
      // Only freshly created, randomly named test files in this project's own sandbox.
      const dir = await fs.mkdtemp(where('recycle-check-'))
      const keep = path.join(dir, 'keep.txt'),
        discard = path.join(dir, 'discard-a-copy.txt')
      const payload = 'DupScan sandbox recycling test ' + path.basename(dir)
      await fs.writeFile(keep, payload, { flag: 'wx' })
      await fs.writeFile(discard, payload, { flag: 'wx' })
      await folder(dir)
      await mode(false)
      await scan()
      await page.getByLabel('保留策略').selectOption('shortest')
      await btn('智能勾选').click()
      await btn('移入回收站').click()
      await page.locator('dialog .confirm-row').getByText('discard-a-copy.txt', { exact: true }).waitFor()
      await shot('confirm')
      await btn('取消').click()
      assert.equal(await fs.readFile(discard, 'utf8'), payload)
      await btn('移入回收站').click()
      await btn('确认移入回收站').click()
      await page.getByText('清理结果', { exact: true }).waitFor({ timeout: 30000 })
      await shot('recycled')
      assert.equal(await fs.readFile(keep, 'utf8'), payload)
      await assert.rejects(fs.access(discard), { code: 'ENOENT' })
      await btn('关闭').click()
      await btn('操作记录').click()
      await page.getByText('已移入回收站', { exact: true }).first().waitFor()
      const lines = (await fs.readFile(where('desktop-data', 'operations.jsonl'), 'utf8')).trim().split('\n')
      const last = JSON.parse(lines.at(-1))
      assert.equal(last.path, discard)
      assert.equal(last.success, true)
      // Saving or refreshing a cleaned report must keep the original findings,
      // even when there are no more actionable groups.
      const snapshot = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('scan_state'))
      assert.equal(snapshot.results.report.progress.groups, 1)
      assert.equal(snapshot.results.report.progress.savings, Buffer.byteLength(payload))
      assert.equal(snapshot.results.report.groups.length, 0)
      const cleanPath = path.join(dir, 'cleaned.dsres')
      await page.evaluate((args) => window.__TAURI_INTERNALS__.invoke('save_result', args), {
        session: snapshot.results.session,
        path: cleanPath,
      })
      const restored = await page.evaluate(
        (args) => window.__TAURI_INTERNALS__.invoke('load_archive', args),
        { session: crypto.randomUUID(), path: cleanPath },
      )
      assert.deepEqual(restored.report.progress, snapshot.results.report.progress)
      assert.equal(restored.report.groups.length, 0)
      await page.reload()
      await page.getByRole('heading', { name: '已处理当前结果' }).waitFor()
      console.log('Recycle Bin confirmation, cancellation, actual recycle, survivor and audit verified')
    }
  })
if (enabled('video'))
  await desktop(
    async (ctx) => {
      const { page, shot } = ctx
      const { folder, mode, scan } = prepare(ctx)
      await folder(where('cases', 'video'))
      await mode(true)
      await scan()
      assert.equal(await page.locator('.group-row').count(), 1)
      assert.equal(await page.locator('.similar-settings .warning').count(), 0)
      await shot('video')
      console.log('FFmpeg detection and real video match verified')
    },
    { video: true },
  )

if (enabled('partial')) {
  const { execFileSync } = await import('node:child_process')
  const sparse = []
  try {
    await desktop(async (ctx) => {
      const { page, btn, shot } = ctx
      const { folder, mode, checkLayout, scan } = prepare(ctx)
      const dir = await fs.mkdtemp(where('partial-check-'))
      const first = path.join(dir, 'first')
      const later = path.join(dir, 'later')
      await fs.mkdir(first)
      await fs.mkdir(later)
      for (const name of ['one.txt', 'two.txt']) {
        await fs.writeFile(path.join(first, name), 'confirmed', { flag: 'wx' })
      }
      // The long jobs give the release build time to show progress. Only set logical
      // length after Windows confirms that the two new sandbox files are sparse.
      for (const marker of ['1', '2']) {
        const file = path.join(later, marker + '.bin')
        await fs.writeFile(file, '', { flag: 'wx' })
        execFileSync(
          path.join(process.env.SystemRoot, 'System32', 'fsutil.exe'),
          ['sparse', 'setflag', file],
          { windowsHide: true, stdio: 'pipe' },
        )
        sparse.push(file)
        await fs.truncate(file, 4 * 1024 ** 3)
      }
      await folder(first)
      await btn('手动输入路径').click()
      await page.getByLabel('文件夹路径').fill(later)
      await btn('添加路径').click()
      await page.getByText('过滤与性能').click()
      await page.getByLabel('磁盘策略').selectOption('hdd')
      await btn('应用设置').click()
      const dialog = page.getByRole('dialog', { name: '取消扫描后保留结果？' })
      const choice = (name) => dialog.getByRole('button', { name, exact: true })
      const ask = async (groups = 1, savings = 9) => {
        await btn('取消扫描').click()
        await dialog.waitFor()
        assert.deepEqual(await dialog.locator('.cancel-count b').allTextContents(), [
          groups + ' 组',
          savings + ' B',
        ])
      }
      const stopAfterPair = async () => {
        await btn('开始扫描').click()
        await page.locator('.metrics strong').nth(1).filter({ hasText: /^1组$/ }).waitFor()
        await ask()
      }
      const badge = page.getByText('已取消 · 部分结果', { exact: true })
      const keep = async (stage) => {
        await choice('保留结果').click()
        await badge.waitFor()
        await page.locator('.group-row').first().waitFor()
        assert.equal(await page.locator('.group-row').count(), 1)
        assert.equal(await page.locator('.metrics strong').last().textContent(), '9B')
        await page.locator('pre').filter({ hasText: 'confirmed' }).last().waitFor()
        await checkLayout()
        await btn('智能勾选').click()
        assert.equal(await page.locator('.selection b').first().textContent(), '1')
        await btn('移入回收站').click()
        await page.locator('dialog .confirm-row').first().waitFor()
        assert.equal(await page.locator('dialog .confirm-row').count(), 1)
        await btn('取消').click()
        await btn('清空选择').click()
        await btn('扫描报告').click()
        const message = await page.locator('.modal .notice.warning').first().innerText()
        assert.ok(message.includes(stage) && message.includes('仅保留已确认的 1 组'), message)
        if (stage === '全量哈希') await shot('kept-report')
        await btn('关闭').click()
        const saved = await page.evaluate(
          async (target) => {
            const invoke = window.__TAURI_INTERNALS__.invoke
            const { results } = await invoke('scan_state')
            await invoke('save_result', { session: results.session, path: target })
            const loaded = await invoke('load_archive', { session: crypto.randomUUID(), path: target })
            return { original: results.report, reloaded: loaded.report }
          },
          path.join(dir, stage + '.dsres'),
        )
        assert.equal(saved.original.partial, true)
        assert.deepEqual(saved.reloaded, saved.original)
        await page.reload()
        await badge.waitFor()
        await page.locator('pre').filter({ hasText: 'confirmed' }).last().waitFor()
        for (const name of ['one.txt', 'two.txt'])
          assert.equal(await fs.readFile(path.join(first, name), 'utf8'), 'confirmed')
      }
      await stopAfterPair()
      await shot('cancel-choice')
      await choice('继续扫描').click()
      await btn('暂停扫描').click()
      await btn('继续扫描').waitFor()
      await ask()
      await page.keyboard.press('Escape')
      await dialog.waitFor({ state: 'hidden' })
      await btn('继续扫描').waitFor()
      await ask()
      await keep('全量哈希')
      await shot('kept-results')
      await stopAfterPair()
      await choice('放弃结果').click()
      await page.getByRole('heading', { name: '扫描已取消' }).waitFor()
      assert.equal(await page.locator('.group-row').count(), 0)
      // A large pair now finishes before the UI can render the cancel button.
      // Equal bigram counts force real edit comparisons on unrelated short texts.
      let seed = 123
      for (let i = 0; i < 2048; i++) {
        const letters = Array.from({ length: 60 }, (_, k) => String.fromCharCode(65 + k))
        for (let k = letters.length - 1; k > 0; k--) {
          seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
          const j = (seed >>> 8) % (k + 1)
          const tmp = letters[k]
          letters[k] = letters[j]
          letters[j] = tmp
        }
        await fs.writeFile(path.join(later, i + '.txt'), '|' + letters.join('|') + '|', { flag: 'wx' })
      }
      await mode(true)
      await btn('视频').click()
      await stopAfterPair()
      await page.setViewportSize({ width: 920, height: 640 })
      const bounds = await dialog.boundingBox()
      assert.ok(
        bounds &&
          bounds.x >= 0 &&
          bounds.y >= 0 &&
          bounds.x + bounds.width <= 920 &&
          bounds.y + bounds.height <= 640,
      )
      await keep('相似度计算')
      await shot('kept-small')
      await page.setViewportSize({ width: 1260, height: 820 })
      if (!(await page.locator('aside').count())) await btn('切换扫描设置').click()

      // Concurrent hash workers, an existing cached pair, and an additional
      // member of the first group must agree on the size of the retained set.
      await mode(false)
      await fs.writeFile(path.join(first, 'three.txt'), 'confirmed', { flag: 'wx' })
      for (const name of ['alpha.txt', 'beta.txt']) {
        await fs.writeFile(path.join(first, name), 'second pair', { flag: 'wx' })
      }
      await page.getByText('过滤与性能').click()
      await page.getByLabel('磁盘策略').selectOption('ssd')
      await page.getByLabel('SSD 并发线程').selectOption('4')
      await btn('应用设置').click()
      await btn('开始扫描').click()
      await page.locator('.metrics strong').last().filter({ hasText: /^29B$/ }).waitFor()
      await ask(2, 29)
      await choice('关闭').click()
      await btn('暂停扫描').waitFor()
      await ask(2, 29)
      await choice('保留结果').click()
      await badge.waitFor()
      await page.locator('.group-row').nth(1).waitFor()
      assert.equal(await page.locator('.group-row').count(), 2)
      assert.equal(await page.locator('.metrics strong').last().textContent(), '29B')
      await btn('智能勾选').click()
      assert.equal(await page.locator('.selection b').first().textContent(), '3')
      // Resuming from the choice must produce a normal complete report, including
      // the files that were in flight when the dialog appeared.
      await btn('开始扫描').click()
      await page.locator('.metrics strong').last().filter({ hasText: /^29B$/ }).waitFor()
      await ask(2, 29)
      await choice('继续扫描').click()
      await page.getByText('已完成', { exact: true }).waitFor({ timeout: 45000 })
      await page.locator('.group-row').nth(2).waitFor()
      assert.equal(await page.locator('.group-row').count(), 3)
      assert.equal(await page.locator('.selection b').first().textContent(), '0')
      assert.equal(await badge.count(), 0)
      await folder(first)
      await scan()
      await page.getByText('已完成', { exact: true }).waitFor()
      assert.equal(await badge.count(), 0)
      assert.equal(await page.locator('.selection b').first().textContent(), '0')
      assert.equal(await page.locator('.variants input:checked').count(), 0)
      console.log(
        'Cancel with matches: resume, paused Escape, exact/similar retention, report, preview, cleanup confirmation, discard, SSD concurrent matches and clean rescan verified',
      )
    })
  } finally {
    for (const file of sparse) await fs.truncate(file, 0)
  }
}

// Run against both the shipping binary (IPC + reload) and the clean UI fixture
// (identical application, except that native pickers return test paths).
if (enabled('archive') || run.includes('picker'))
  await desktop(async (ctx) => {
    const { page, btn, shot } = ctx
    const { folder, scan, checkLayout } = prepare(ctx)
    const fixture = run.includes('picker')
    const dir = await fs.mkdtemp(where('archive-check-'))
    const invoke = (cmd, args = {}) =>
      page.evaluate(([name, params]) => window.__TAURI_INTERNALS__.invoke(name, params), [cmd, args])
    const state = () => invoke('scan_state')
    const dialogPath = async (target) => {
      assert.ok(fixture && target.startsWith(dir + path.sep))
      assert.ok(
        await page.evaluate((p) => {
          if (!window.archiveTest) return false
          window.archiveTest.path = p
          return true
        }, target),
      )
    }
    const save = async (target, progress = false) => {
      if (fixture) {
        await dialogPath(target)
        await btn(progress ? '保存进度' : '保存结果').click()
        await page.getByText(progress ? '扫描进度已保存' : '扫描结果已保存', { exact: true }).waitFor()
      } else {
        const snapshot = await state()
        const session = (progress ? snapshot.active : snapshot.results).session
        await invoke(progress ? 'save_progress' : 'save_result', { session, path: target })
      }
      const payload = JSON.parse(await fs.readFile(target, 'utf8'))
      if (progress) assert.equal(payload.phase.kind, payload.progress.stage)
      return payload
    }
    const load = async (target) => {
      if (fixture) {
        await dialogPath(target)
        await btn('加载存档').first().click()
      } else {
        await invoke('load_archive', { session: crypto.randomUUID(), path: target })
        await page.reload()
      }
    }
    const sample = async (name, n) => {
      const root = path.join(dir, name)
      await fs.mkdir(root)
      for (let i = 1; i <= n; i++)
        await fs.writeFile(path.join(root, name + i + '.txt'), 'content ' + name, { flag: 'wx' })
      await folder(root)
      await scan()
      await page
        .locator('pre')
        .first()
        .filter({ hasText: 'content ' + name })
        .waitFor()
    }
    const emptySelection = async () => {
      assert.equal(await page.locator('.selection b').first().textContent(), '0')
      assert.equal(await page.locator('.preview-card input:checked,.variants input:checked').count(), 0)
      assert.ok(await btn('移入回收站').isDisabled())
    }
    await sample('bravo', 2)
    const target = path.join(dir, 'bravo.dsres')
    const sentinel = target + '.tmp'
    await fs.writeFile(sentinel, 'unchanged', { flag: 'wx' })
    const saved = await save(target)
    assert.equal(saved.report.groups.length, 1)
    assert.equal(await fs.readFile(sentinel, 'utf8'), 'unchanged')
    for (const n of [2, 3]) {
      await sample('alpha' + n, n)
      const old = (await state()).results.session
      await btn('智能勾选').click()
      assert.equal(await page.locator('.selection b').first().textContent(), String(n - 1))
      await load(target)
      await page.locator('pre').first().filter({ hasText: 'content bravo' }).waitFor()
      await emptySelection()
      const loaded = (await state()).results
      assert.notEqual(old, loaded.session)
      await assert.rejects(invoke('file_preview', { session: old, id: 0 }), /过期/)
      assert.ok(loaded.report.groups[0].files.every((f) => f.path.includes('bravo')))
      if (n === 2 && fixture) await shot('archive-switch')
    }
    const broken = path.join(dir, 'broken.dsres')
    await fs.writeFile(broken, 'invalid json', { flag: 'wx' })
    const prior = (await state()).results.session
    await assert.rejects(invoke('load_archive', { session: crypto.randomUUID(), path: broken }), /存档/)
    assert.equal((await state()).results.session, prior)
    await folder(where('stress'))
    await page.getByText('过滤与性能').click()
    await page.getByLabel('磁盘策略').selectOption('hdd')
    await btn('应用设置').click()
    await btn('开始扫描').click()
    await btn('暂停扫描').click()
    await btn('继续扫描').waitFor()
    const progressFile = path.join(dir, 'checkpoint.dsprog')
    const checkpoint = await save(progressFile, true)
    assert.equal(checkpoint.progress.groups, 0)
    await page.reload()
    await btn('继续扫描').waitFor()
    await btn('取消扫描').click()
    await page.getByRole('heading', { name: '扫描已取消' }).waitFor()
    await load(target)
    await page.locator('.group-row').first().waitFor()
    await btn('切换扫描设置').click()
    assert.equal(await page.locator('aside').count(), 0)
    await load(progressFile)
    await btn('继续扫描').waitFor()
    const copy = await save(path.join(dir, 'copied.dsprog'), true)
    assert.deepEqual(copy.options, checkpoint.options)
    assert.deepEqual(copy.phase, checkpoint.phase)
    await btn('取消扫描').click()
    await page.getByRole('heading', { name: '扫描已取消' }).waitFor()
    await btn('开始扫描').waitFor()
    await checkLayout()
    if (fixture) await shot('archive-cancel')
    await load(progressFile)
    await btn('继续扫描').waitFor()
    await btn('继续扫描').click()
    await page.locator('.group-row').first().waitFor({ timeout: 45000 })
    assert.equal((await page.locator('.list-label span').textContent()).replaceAll(',', ''), '10020')
    await emptySelection()
    console.log(
      'Result switch (overlapping IDs), failed load, progress save, reload, resume, cancel and sidebar recovery verified',
      fixture ? 'with scripted picker' : 'on release binary',
    )
  })
