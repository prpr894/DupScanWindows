import { desktop, where } from './ui.mjs'
import fs from 'node:fs/promises'
import path from 'node:path'
import { strict as assert } from 'node:assert'

const median = (rows, pick) => rows.map(pick).sort((a, b) => a - b)[Math.floor(rows.length / 2)]
await desktop(async ({ page }) => {
  const large = await fs.mkdtemp(where('perf-similar-'))
  for (let start = 0; start < 4000; start += 100) {
    await Promise.all(
      Array.from({ length: 100 }, (_, i) =>
        fs.writeFile(
          path.join(large, 'sample-' + String(start + i).padStart(5, '0') + '.txt'),
          'Same small text in each sample file',
          { flag: 'wx' },
        ),
      ),
    )
  }
  const scenarios = [
    { mode: 'exact', disk: 'ssd', workers: 6, root: where('bench'), groups: 600, members: 1200, hits: 3400 },
    { mode: 'similar', disk: 'hdd', workers: 1, root: large, groups: 1, members: 4000, hits: 4000 },
  ]
  const samples = []
  for (const { mode, disk, workers, root, groups, members, hits } of scenarios) {
    const rows = []
    for (let i = 0; i < 6; i++) {
      const row = await page.evaluate(
        async (options) => {
          const session = crypto.randomUUID()
          const start = performance.now()
          const report = await window.__TAURI_INTERNALS__.invoke('start_scan', { session, options })
          return {
            ipcMs: Math.round(performance.now() - start),
            scanMs: report.progress.elapsedMs,
            stages: report.stages.map((s) => s.elapsedMs),
            hits: report.progress.cacheHits,
            readBytes: report.progress.readBytes,
            done: report.progress.stage === 'done' && !report.partial,
            groups: report.groups.length,
            members: report.groups.reduce((n, g) => n + g.files.length, 0),
            errors: report.progress.errors,
          }
        },
        { mode, disk, workers, roots: [root], kinds: ['text'] },
      )
      assert.ok(row.done)
      assert.equal(row.errors, 0)
      assert.equal(row.groups, groups)
      assert.equal(row.members, members)
      if (i === 0) continue // warm the cache
      assert.equal(row.hits, hits)
      assert.equal(row.readBytes, 0)
      rows.push(row)
    }
    const summary = {
      scanMs: median(rows, (r) => r.scanMs),
      lastStageMs: median(rows, (r) => r.stages.at(-1)),
      ipcMs: median(rows, (r) => r.ipcMs),
    }
    console.log(mode, 'warm median', summary)
    samples.push({ mode, disk, workers, summary, rows })
  }
  await fs.writeFile(where('desktop-performance.json'), JSON.stringify(samples, null, 2) + '\n')
})
