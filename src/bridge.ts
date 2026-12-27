import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open, save } from '@tauri-apps/plugin-dialog'
import type {
  CancelPrompt,
  Cleanup,
  Entry,
  LoadedArchive,
  Options,
  Preview,
  Progress,
  Report,
  ScanAction,
  ScanFinished,
  ScanState,
} from './model'

export const desktop = isTauri()
export const api = {
  folders: () => open({ directory: true, multiple: true, title: '选择要扫描的文件夹或驱动器' }),
  pickSaveResult: (defaultPath: string) =>
    save({
      title: '保存扫描结果',
      defaultPath,
      filters: [{ name: 'DupScan 扫描结果', extensions: ['dsres'] }],
    }),
  pickSaveProgress: (defaultPath: string) =>
    save({
      title: '保存扫描进度',
      defaultPath,
      filters: [{ name: 'DupScan 扫描进度', extensions: ['dsprog'] }],
    }),
  pickArchive: () =>
    open({
      title: '加载扫描结果或进度',
      multiple: false,
      directory: false,
      filters: [
        { name: 'DupScan 存档', extensions: ['dsres', 'dsprog'] },
        { name: 'DupScan 扫描结果', extensions: ['dsres'] },
        { name: 'DupScan 扫描进度', extensions: ['dsprog'] },
      ],
    }),
  saveResult: (session: string, path: string) => invoke<void>('save_result', { session, path }),
  saveProgress: (session: string, path: string) => invoke<void>('save_progress', { session, path }),
  loadArchive: (session: string, path: string) => invoke<LoadedArchive>('load_archive', { session, path }),
  probe: () => invoke<boolean>('ffmpeg_available'),
  state: () => invoke<ScanState>('scan_state'),
  scan: (options: Options, session: string) => invoke<Report>('start_scan', { options, session }),
  control: (session: string, action: ScanAction) =>
    invoke<CancelPrompt | null>('scan_control', { session, action }),
  preview: (session: string, id: number) => invoke<Preview>('file_preview', { session, id }),
  reveal: (session: string, id: number) => invoke<void>('reveal_file', { session, id }),
  clean: (session: string, ids: number[]) => invoke<Cleanup>('recycle_selected', { session, ids }),
  history: () => invoke<Entry[]>('operation_history'),
  onProgress: (cb: (session: string, p: Progress) => void) =>
    listen<{ session: string; progress: Progress }>('scan-progress', (e) =>
      cb(e.payload.session, e.payload.progress),
    ),
  onFinished: (cb: (payload: ScanFinished) => void) =>
    listen<ScanFinished>('scan-finished', (e) => cb(e.payload)),
  onDrop: (cb: (paths: string[] | null) => void) =>
    getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === 'drop') cb(payload.paths)
      else if (payload.type === 'enter') cb(null)
      else if (payload.type === 'leave') cb([])
    }),
}
