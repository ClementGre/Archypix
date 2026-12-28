import {create} from 'zustand'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {apiErrorMessage} from '@/api/client'
import type {Sink} from '@/lib/saveStream'
import type {DownloadFile} from '@/lib/types'
import {type DownloadSource, type Failure, nameEntries, splitEntries, zipStream} from '@/lib/zipDownload'

export interface DownloadRequest {
    /** Names the zip, without its extension. */
    name: string
    source: DownloadSource
}

export interface DownloadJob {
    name: string
    files: number
    bytes: number
    doneFiles: number
    doneBytes: number
}

interface DownloadStore {
    /** Waiting for the user's confirmation in the download dialog. */
    request: DownloadRequest | null
    job: DownloadJob | null
    ask: (name: string, source: DownloadSource) => void
    dismiss: () => void
    run: (request: DownloadRequest, files: DownloadFile[], sink: Sink) => Promise<void>
    cancel: () => void
}

const PROGRESS_MS = 250

let running: AbortController | null = null

const warnBeforeLeaving = (e: BeforeUnloadEvent) => e.preventDefault()

/** One download at a time: they would only share the same bandwidth. */
export const useDownloadStore = create<DownloadStore>((set, get) => ({
    request: null,
    job: null,

    ask: (name, source) => {
        if (get().job) notify('A download is already running')
        else set({request: {name, source}})
    },
    dismiss: () => set({request: null}),
    cancel: () => running?.abort(),

    run: async ({name, source}, files, sink) => {
        const abort = running = new AbortController()
        const job: DownloadJob = {
            name,
            files: files.length,
            bytes: totalBytes(files),
            doneFiles: 0,
            doneBytes: 0,
        }
        const failures: Failure[] = []
        let shownAt = 0
        const show = () => {
            if (Date.now() - shownAt < PROGRESS_MS) return
            shownAt = Date.now()
            set({job: {...job}})
        }
        const progress = {
            onBytes: (n: number) => {
                job.doneBytes += n
                show()
            },
            onFile: () => {
                job.doneFiles++
                show()
            },
            onFailure: (f: Failure) => void failures.push(f),
        }
        set({request: null, job: {...job}})
        window.addEventListener('beforeunload', warnBeforeLeaving)
        const wakeLock = await navigator.wakeLock?.request('screen').catch(() => null)
        try {
            const parts = splitEntries(nameEntries(files), sink.maxBytes)
            for (const [i, part] of parts.entries()) {
                const suffix = parts.length > 1 ? ` (${i + 1} of ${parts.length})` : ''
                await sink.save(`${name}${suffix}.zip`, zipStream(part, source, progress, abort.signal), abort)
            }
            announce(name, files.length, failures)
        } catch (e) {
            if (!abort.signal.aborted) toast.error('The download failed', {description: apiErrorMessage(e)})
        } finally {
            window.removeEventListener('beforeunload', warnBeforeLeaving)
            void wakeLock?.release()
            running = null
            set({job: null})
        }
    },
}))

export const totalBytes = (files: DownloadFile[]) => files.reduce((sum, f) => sum + (f.file_size ?? 0), 0)

function announce(name: string, total: number, failures: Failure[]) {
    if (!failures.length) {
        notify(`${name} is downloaded`)
        return
    }
    toast.warning(`${failures.length} of ${total} files are missing from ${name}`, {
        description: 'The zip has a text file that lists them.',
        duration: Infinity,
    })
}
