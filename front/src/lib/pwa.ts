// PWA wiring (feature 41 §5): service-worker registration, the update prompt, the install prompt.
import {useSyncExternalStore} from 'react'
import {toast} from 'sonner'
import {APP_BASE} from '@/lib/constants'

interface BeforeInstallPromptEvent extends Event {
    prompt: () => Promise<void>
    userChoice: Promise<{ outcome: 'accepted' | 'dismissed' }>
}

let deferred: BeforeInstallPromptEvent | null = null
const listeners = new Set<() => void>()
const notify = () => listeners.forEach((l) => l())

/** Registers the SW at the app root (`APP_BASE`, so any path prefix works) and keeps the install
 *  prompt Chromium offers for a later, user-initiated install. */
export function initPwa(): void {
    window.addEventListener('beforeinstallprompt', (e) => {
        e.preventDefault()
        deferred = e as BeforeInstallPromptEvent
        notify()
    })
    window.addEventListener('appinstalled', () => {
        deferred = null
        notify()
    })
    if (!('serviceWorker' in navigator) || import.meta.env.DEV) return
    void purgeStaleShares()
    void navigator.serviceWorker.register(new URL('sw.js', APP_BASE), {scope: APP_BASE.pathname}).then((reg) => {
        // A new version took over an already-controlled page: offer the reload rather than forcing it.
        const hadController = !!navigator.serviceWorker.controller
        navigator.serviceWorker.addEventListener('controllerchange', () => {
            if (hadController) toast('A new version of Archypix is ready', {
                action: {label: 'Reload', onClick: () => window.location.reload()},
                duration: Infinity,
            })
        })
        void reg.update()
    })
}

export const isStandalone = () =>
    window.matchMedia('(display-mode: standalone)').matches
    || (navigator as Navigator & { standalone?: boolean }).standalone === true

/** iOS Safari never fires `beforeinstallprompt`: installing is Share → Add to Home Screen. */
export const isIos = () => /iphone|ipad|ipod/i.test(navigator.userAgent)

export type InstallMode = 'prompt' | 'ios' | null

function installMode(): InstallMode {
    if (isStandalone()) return null
    if (deferred) return 'prompt'
    return isIos() ? 'ios' : null
}

/** How the app can be installed here, if at all. */
export function useInstallMode(): InstallMode {
    return useSyncExternalStore((l) => {
        listeners.add(l)
        return () => listeners.delete(l)
    }, installMode)
}

/** Shows the browser's install prompt, or the iOS hint. */
export async function install(): Promise<void> {
    if (deferred) {
        await deferred.prompt()
        deferred = null
        notify()
    } else if (isIos()) {
        toast('Install Archypix', {description: 'Tap Share, then “Add to Home Screen”.'})
    }
}

const SHARE_INBOX = 'archypix-share-inbox'
const SHARE_TTL_MS = 10 * 60_000

/** Drops shared files never picked up (e.g. an abandoned sign-in), so none linger on a shared device. */
async function purgeStaleShares(): Promise<void> {
    if (!('caches' in window) || !(await caches.has(SHARE_INBOX))) return
    const inbox = await caches.open(SHARE_INBOX)
    const now = Date.now()
    await Promise.all((await inbox.keys()).map(async (r) => {
        const at = Number((await inbox.match(r))?.headers.get('X-Received-At') ?? 0)
        if (now - at > SHARE_TTL_MS) await inbox.delete(r)
    }))
}

/** The files a Web Share Target POST parked under `key` (feature 41 §5.4), taken out of the inbox. */
export async function takeSharedFiles(key: string): Promise<File[]> {
    if (!('caches' in window)) return []
    const inbox = await caches.open(SHARE_INBOX)
    const prefix = new URL(`share-inbox/${key}/`, APP_BASE).href
    const requests = (await inbox.keys()).filter((r) => r.url.startsWith(prefix))
    const files = await Promise.all(requests.map(async (r) => {
        const res = await inbox.match(r)
        await inbox.delete(r)
        if (!res) return null
        const name = decodeURIComponent(res.headers.get('X-Filename') ?? 'shared')
        return new File([await res.blob()], name, {type: res.headers.get('Content-Type') ?? ''})
    }))
    return files.filter((f): f is File => !!f)
}
