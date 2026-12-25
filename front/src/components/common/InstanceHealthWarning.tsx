import {useEffect, useState} from 'react'
import {TriangleAlert} from 'lucide-react'
import {getInfoAt} from '@/api/resolve'
import {originFor} from '@/lib/constants'

type Health = 'checking' | 'ok' | 'cors' | 'down'

/**
 * Actively probes an instance (feature 25) instead of showing a blanket CORS caveat: it pings
 * its public API and reports only a *real* problem — the instance is unreachable,
 * or it is reachable but rejects this app's origin (CORS). Renders nothing while checking or when the
 * instance is reachable with a valid CORS config.
 */
export function InstanceHealthWarning({instance, origin, corsHint = ''}: {
    instance: string
    /** Where to reach it, when `instance` is not a bare domain. */
    origin?: string
    /** What its operator can do about a rejected origin. */
    corsHint?: string
}) {
    const [health, setHealth] = useState<Health>('checking')

    useEffect(() => {
        const domain = instance?.trim()
        if (!domain) {
            setHealth('checking')
            return
        }
        setHealth('checking')
        let cancelled = false
        // Debounce so we don't probe on every keystroke while the domain is being typed.
        const t = setTimeout(async () => {
            const result = await probe(origin ?? originFor(domain))
            if (!cancelled) setHealth(result)
        }, 600)
        return () => {
            cancelled = true
            clearTimeout(t)
        }
    }, [instance, origin])

    if (health === 'checking' || health === 'ok') return null

    const message =
        health === 'cors'
            ? `Reached ${instance}, but it rejected this app's origin (CORS). You are not allowed to connect to this domain from this frontend. ${corsHint}`
            : `Can’t reach ${instance}. Check the domain and that it is online.`
    const tone =
        health === 'cors'
            ? 'border-amber-500/40 bg-amber-500/10 text-amber-600 dark:text-amber-400'
            : 'border-destructive/40 bg-destructive/10 text-destructive'

    return (
        <div className={`flex items-start gap-2 rounded-md border px-3 py-2 text-xs ${tone}`}>
            <TriangleAlert className="mt-0.5 h-3.5 w-3.5 shrink-0"/>
            <span>{message}</span>
        </div>
    )
}

/**
 * Classify an instance's reachability on its public API: `/info` answers any origin (feature 25), so it only says where
 * the API is. A fetch that resolves, whatever the status, means CORS is fine; when it throws, an opaque `no-cors` one
 * still succeeds if the host is up but refuses this origin.
 */
async function probe(origin: string): Promise<Health> {
    const info = await getInfoAt(origin).catch(() => null)
    const url = info ? `${info.api_url}/api/public/registration-info` : `${origin}/archypix-resolver/info`
    const reaches = (init?: RequestInit) => fetch(url, init).then(() => true, () => false)
    if (await reaches()) return 'ok'
    return await reaches({mode: 'no-cors'}) ? 'cors' : 'down'
}
