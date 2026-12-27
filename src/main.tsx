import { useCallback, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import {
  CircleHelp,
  FolderOpen,
  FolderPlus,
  History,
  Info,
  PanelLeftClose,
  PanelLeftOpen,
  Save,
  ShieldCheck,
  X,
} from 'lucide-react'
import { api, desktop } from './bridge'
import { ScanSession } from './scanSession'
import { CancelModal, Help, HistoryModal, ReportModal } from './Common'
import {
  archiveName,
  defaults,
  type CancelPrompt,
  type ScanAction,
  type ScanFinished,
  type ScanState,
  type Options,
  type Entry,
  type Progress,
  type Report,
} from './model'
import { Overview, Empty, Scanning } from './Overview'
import { Settings } from './Settings'
import { Results } from './Results'
import './style.css'
import './results.css'

function App() {
  const [options, setOptions] = useState<Options>(defaults)
  const [ffmpeg, setFFmpeg] = useState<boolean | null>(null)
  const [progress, setProgress] = useState<Progress | null>(null)
  const [report, setReport] = useState<Report | null>(null)
  const [running, setRunning] = useState(false)
  const [stopping, setStopping] = useState(false)
  const [cancelPrompt, setCancelPrompt] = useState<CancelPrompt | null>(null)
  const [pending, setPending] = useState(false)
  const [cancelled, setCancelled] = useState(false)
  const [cleaning, setCleaning] = useState(false)
  const [io, setIo] = useState<'restoring' | 'loading' | 'saving' | null>(desktop ? 'restoring' : null)
  const ioLock = useRef(desktop)
  const [panel, setPanel] = useState(true)
  const [modal, setModal] = useState<'history' | 'report' | 'help' | 'last' | null>(null)
  const [logs, setLogs] = useState<Entry[]>([])
  const [drag, setDrag] = useState(false)
  const [message, notify] = useState('')
  const timer = useRef<number>(0)
  const [session, setSession] = useState('')
  const [scans] = useState(() => new ScanSession())
  const busy = cleaning || running || io !== null
  // The settings toggle belongs to the report. Without a report, always
  // provide a way to start a new scan, even after cancelling a restored one.
  const showPanel = panel || !report
  function beginIo(action: 'loading' | 'saving') {
    if (ioLock.current) return false
    ioLock.current = true
    setDrag(false)
    setIo(action)
    return true
  }
  const endIo = useCallback(() => {
    ioLock.current = false
    setIo(null)
  }, [])
  const change = useCallback((value: React.SetStateAction<Options>) => {
    // A changed scan scope must never retain a prior cleanup selection.
    setOptions(value)
    setReport(null)
    setProgress(null)
    setCancelled(false)
  }, [])
  const warn = useCallback((text: string) => {
    window.clearTimeout(timer.current)
    notify(text)
    timer.current = window.setTimeout(() => notify(''), 5200)
  }, [])
  const add = useCallback(
    (paths: string[]) => {
      if (!paths.length) return
      setPanel(true)
      change((o) => {
        const seen = new Set<string>()
        const roots = [...o.roots, ...paths.map((p) => p.trim().replace(/^"|"$/g, ''))].filter((p) => {
          const key = p.replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase()
          if (!key || seen.has(key)) return false
          seen.add(key)
          return true
        })
        return { ...o, roots }
      })
    },
    [change],
  )
  const showResults = useCallback((id: string, r: Report) => {
    setSession(id)
    setReport(r)
    setProgress(r.progress)
    setCancelled(false)
    if (r.groups.length && window.innerWidth < 1090) setPanel(false)
  }, [])
  const finishScan = useCallback(
    (id: string, r: Report | null, error: string | null) => {
      if (!scans.finish(id)) return
      setCancelPrompt(null)
      setPending(false)
      setRunning(false)
      setStopping(false)
      notify('')
      if (r) showResults(id, r)
      else {
        if (error === '扫描已取消') setCancelled(true)
        else if (error) warn(error)
        setProgress(null)
      }
    },
    [scans, showResults, warn],
  )
  const finishAttached = useCallback(
    async (done: ScanFinished | undefined) => {
      if (!done) return
      if (done.error) return finishScan(done.session, null, done.error)
      try {
        const { results } = await api.state()
        if (results?.session !== done.session) throw new Error('扫描结果已过期，请重新扫描。')
        finishScan(done.session, results.report, null)
      } catch (error) {
        finishScan(done.session, null, String(error))
      }
    },
    [finishScan],
  )
  const attach = useCallback(
    (task: ScanState['active']) => {
      const done = scans.attach(task?.session)
      if (!task) return
      setOptions(task.options)
      setProgress(task.progress)
      setReport(null)
      setCancelled(false)
      setRunning(true)
      setStopping(false)
      setCancelPrompt(null)
      void finishAttached(done)
    },
    [scans, finishAttached],
  )
  useEffect(() => {
    if (!desktop) return
    const onContextMenu = (e: MouseEvent) => {
      const target = e.target
      const editable =
        target instanceof HTMLElement && !!target.closest('input, textarea, [contenteditable="true"]')
      if (!editable && !window.getSelection()?.toString()) {
        e.preventDefault()
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      const key = e.key.toLowerCase()
      const reload = e.key === 'F5' || ((e.ctrlKey || e.metaKey) && key === 'r')
      const historyNav = e.altKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')
      if (reload || historyNav) e.preventDefault()
    }
    window.addEventListener('contextmenu', onContextMenu)
    window.addEventListener('keydown', onKeyDown)
    return () => {
      window.removeEventListener('contextmenu', onContextMenu)
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [])
  useEffect(() => {
    if (!desktop) return
    let disposed = false
    scans.beginAttach()
    void api
      .probe()
      .then((v) => {
        if (!disposed) setFFmpeg(v)
      })
      .catch(() => {
        if (!disposed) setFFmpeg(false)
      })
    const offProgress = api.onProgress((id, p) => {
      if (!disposed && scans.active === id) setProgress(p)
    })
    const offFinished = api.onFinished((event) => {
      if (!disposed) void finishAttached(scans.receive(event))
    })
    void Promise.all([offProgress, offFinished])
      .then(() => api.state())
      .then((s) => {
        if (disposed) return
        attach(s.active)
        if (!s.active && s.results) {
          setOptions(s.results.options)
          showResults(s.results.session, s.results.report)
        }
      })
      .catch((error) => {
        if (disposed) return
        scans.attach()
        warn(String(error))
      })
      .finally(() => {
        if (!disposed) endIo()
      })
    return () => {
      disposed = true
      void offProgress.then(
        (stop) => stop(),
        () => {},
      )
      void offFinished.then(
        (stop) => stop(),
        () => {},
      )
    }
  }, [attach, endIo, finishAttached, scans, showResults, warn])
  useEffect(() => {
    if (!desktop || busy || modal) return
    const off = api.onDrop((paths) => {
      if (ioLock.current || scans.active || document.querySelector('dialog[open]')) return
      setDrag(paths === null)
      if (paths?.length) add(paths)
    })
    return () => {
      void off.then((stop) => stop())
    }
  }, [busy, modal, add, scans])
  async function browse() {
    if (!desktop) {
      warn('请在 DupScan 桌面应用中选择本地文件夹。')
      return
    }
    try {
      const folders = await api.folders()
      if (folders) add(folders)
    } catch (e) {
      warn(String(e))
    }
  }
  async function scan() {
    if (!desktop) {
      warn('请使用桌面应用运行扫描。')
      return
    }
    if (scans.active || ioLock.current || busy) return
    const id = crypto.randomUUID()
    scans.start(id)
    setProgress(null)
    setReport(null)
    setRunning(true)
    setCancelled(false)
    notify('')
    try {
      const r = await api.scan(options, id)
      finishScan(id, r, null)
    } catch (e) {
      finishScan(id, null, String(e))
    }
  }
  async function control(action: ScanAction) {
    const id = scans.active
    if (!id || ioLock.current || pending || stopping) return
    setPending(true)
    try {
      const prompt = await api.control(id, action)
      if (scans.active !== id) return
      setCancelPrompt(prompt)
      if (prompt) {
        setProgress((p) => p && { ...p, paused: true, groups: prompt.groups, savings: prompt.savings })
      } else if (action === 'pause' || action === 'resume') {
        setProgress((p) => p && { ...p, paused: action === 'pause' })
      } else {
        setStopping(true)
      }
    } catch (e) {
      if (scans.active !== id) return
      setCancelPrompt(null)
      if (!String(e).includes('任务已结束')) warn(String(e))
      setStopping(false)
    } finally {
      if (scans.active === id) setPending(false)
    }
  }
  function dismissCancel() {
    if (cancelPrompt?.wasPaused) setCancelPrompt(null)
    else void control('resume')
  }
  function log(entries: Entry[]) {
    setLogs(entries)
    setModal('last')
  }
  async function history() {
    try {
      setLogs(desktop ? await api.history() : [])
      setModal('history')
    } catch (e) {
      warn(String(e))
    }
  }
  async function saveResultFile() {
    if (!desktop || !report || busy || !beginIo('saving')) return
    try {
      const target = await api.pickSaveResult(archiveName('DupScan结果', 'dsres'))
      if (!target) return
      await api.saveResult(session, target)
      warn('扫描结果已保存')
    } catch (e) {
      warn(String(e))
    } finally {
      endIo()
    }
  }
  async function saveProgressFile() {
    const id = scans.active
    if (!desktop || !id || !progress?.paused || pending || stopping || !beginIo('saving')) return
    try {
      const target = await api.pickSaveProgress(archiveName('DupScan进度', 'dsprog'))
      if (!target) return
      await api.saveProgress(id, target)
      warn('扫描进度已保存')
    } catch (e) {
      warn(String(e))
    } finally {
      endIo()
    }
  }
  async function loadArchiveFile() {
    if (!desktop) {
      warn('请在 DupScan 桌面应用中加载存档。')
      return
    }
    if (busy || scans.active || !beginIo('loading')) return
    try {
      const picked = await api.pickArchive()
      if (!picked || Array.isArray(picked)) return
      const id = crypto.randomUUID()
      scans.beginAttach()
      const loaded = await api.loadArchive(id, picked)
      if (loaded.kind === 'result') {
        scans.attach()
        setOptions(loaded.options)
        showResults(loaded.session, loaded.report)
        warn('已加载扫描结果')
      } else {
        warn('已加载扫描进度（已暂停），可继续或取消扫描')
        attach(loaded)
      }
    } catch (e) {
      scans.attach()
      warn(String(e))
    } finally {
      endIo()
    }
  }
  const showReport = () => setModal('report')
  const close = () => setModal(null)
  return (
    <div className="app">
      <header className="topbar">
        <img width={34} height={34} src="/mark.svg" alt="" />
        <div className="brand">DupScan</div>
        <div className="separator" />
        <span className="subtitle">重复文件扫描</span>
        <span className="local ml-auto">
          <ShieldCheck />
          仅在本地处理
        </span>
        <div className="separator" />
        {report && (
          <button disabled={busy} onClick={saveResultFile}>
            <Save />
            保存结果
          </button>
        )}
        <button disabled={busy} aria-label="加载存档" onClick={loadArchiveFile}>
          <FolderOpen />
          {io === 'loading' ? '加载中…' : '加载存档'}
        </button>
        <button onClick={history}>
          <History />
          操作记录
        </button>
        <button onClick={() => setModal('help')}>
          <CircleHelp />
          使用帮助
        </button>
      </header>
      <div className="workspace" inert={io !== null} aria-busy={io !== null}>
        {showPanel && <Settings {...{ options, change, busy, ffmpeg, browse, add, scan, running }} />}
        <main>
          <div className="summary">
            {report && (
              <button
                className="icon panel-toggle"
                onClick={() => setPanel(!panel)}
                title={panel ? '收起扫描设置' : '展开扫描设置'}
                aria-label="切换扫描设置"
              >
                {panel ? <PanelLeftClose /> : <PanelLeftOpen />}
              </button>
            )}
            <Overview {...{ progress, report, running, showReport, cancelled }} mode={options.mode} />
          </div>
          {running ? (
            <Scanning
              p={progress}
              mode={options.mode}
              act={control}
              saveProgress={saveProgressFile}
              saving={io === 'saving'}
              stopping={stopping}
              pending={pending}
            />
          ) : report?.groups.length ? (
            <Results key={session} {...{ report, session, setReport, busy, setCleaning, log, warn }} />
          ) : (
            <Empty
              ready={!!options.roots.length}
              {...{ report, browse, showReport, cancelled }}
              loadArchive={loadArchiveFile}
              saveResult={saveResultFile}
              saving={busy}
            />
          )}
        </main>
      </div>
      {modal === 'help' && <Help close={close} />}
      {cancelPrompt && (
        <CancelModal prompt={cancelPrompt} busy={pending} close={dismissCancel} act={control} />
      )}
      {modal === 'report' && report && <ReportModal report={report} close={close} />}
      {(modal === 'history' || modal === 'last') && (
        <HistoryModal entries={logs} last={modal === 'last'} close={close} />
      )}
      {drag && (
        <div className="drop">
          <FolderPlus />
          松开以添加扫描位置
        </div>
      )}
      {message && (
        <div className="toast" role="status">
          <Info />
          {message}
          <button onClick={() => notify('')} aria-label="关闭提示">
            <X />
          </button>
        </div>
      )}
    </div>
  )
}

createRoot(document.getElementById('root')!).render(<App />)
