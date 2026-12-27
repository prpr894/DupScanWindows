import { describe, expect, it } from 'vitest'
import { ScanSession } from '../../src/scanSession'

const done = { session: 'task', error: null }
const cancelled = { session: 'task', error: '扫描已取消' }

describe('desktop scan completion', () => {
  it('uses the direct start_scan reply only, regardless of event order', () => {
    const scans = new ScanSession()
    scans.start('task')
    expect(scans.receive(done)).toBeUndefined()
    expect(scans.active).toBe('task')
    expect(scans.finish('task')).toBe(true)
    expect(scans.receive(done)).toBeUndefined()
    expect(scans.finish('task')).toBe(false)
  })

  it('delivers a single completion for a restored scan', () => {
    const scans = new ScanSession()
    scans.beginAttach()
    expect(scans.attach('task')).toBeUndefined()
    expect(scans.receive({ session: 'previous', error: null })).toBeUndefined()
    expect(scans.receive(done)).toEqual(done)
    expect(scans.receive(done)).toBeUndefined()
    expect(scans.finish('task')).toBe(true)
    expect(scans.active).toBe('')
  })

  it.each([done, cancelled])(
    'keeps a matching event arriving before scan_state resolves ($error)',
    (event) => {
      const scans = new ScanSession()
      scans.beginAttach()
      expect(scans.receive(event)).toBeUndefined()
      scans.receive({ session: 'old-task', error: null })
      expect(scans.attach('task')).toEqual(event)
      expect(scans.receive(event)).toBeUndefined()
      expect(scans.finish('task')).toBe(true)
    },
  )

  it('ignores queued notifications when a result is already available or loading failed', () => {
    const scans = new ScanSession()
    scans.beginAttach()
    scans.receive(cancelled)
    expect(scans.attach()).toBeUndefined()
    expect(scans.active).toBe('')
    scans.start('next')
    expect(scans.finish('task')).toBe(false)
    expect(scans.active).toBe('next')
  })
})
