import {originFor} from '@/lib/constants'

/** A demo instance's credentials and seed status (feature 42 §7). */
export interface DemoInfo {
    username: string
    password: string
    status: 'seeding' | 'processing' | 'ready' | 'failed'
    error?: string
    warnings?: string[]
}

/** Bootstrap discovery shape returned by `GET /archypix-resolver/info` (feature 25). */
export interface ResolverInfo {
    is_resolver: boolean
    /** Base URL for the heavier surface: `${api_url}/api/public/register`, `/api/resolver-admin/...`. */
    api_url: string
    /** The answering resolver's or backend's version. */
    version?: string
    demo?: DemoInfo
}

export interface ResolvedConnection {
    /** Owning backend base URL (scheme + host) to talk to for the authenticated API. */
    backendUrl: string
    /** Whether the queried domain is fronted by a resolver (⇒ a fleet dashboard exists). */
    isResolver: boolean
    /** Resolver `api_url` (`…/archypix-resolver`) when `isResolver`, else `null`. */
    resolverUrl: string | null
}

function normalizeBase(url: string): string {
    return url.trim().replace(/\/+$/, '')
}

/**
 * Bootstrap a domain: `GET {domain}/archypix-resolver/info`. Answered directly at the domain by
 * whatever sits there (a standalone backend ⇒ `is_resolver:false`; a resolver ⇒ `is_resolver:true`).
 * Throws a human-readable error on failure.
 */
export async function getResolverInfo(domain: string): Promise<ResolverInfo> {
    return getInfoAt(originFor(domain), domain)
}

/** `GET {origin}/archypix-resolver/info`; a backend answers it at its own origin too. */
export async function getInfoAt(origin: string, label = origin): Promise<ResolverInfo> {
    let res: Response
    try {
        res = await fetch(`${origin}/archypix-resolver/info`, {headers: {Accept: 'application/json'}})
    } catch {
        throw new Error(`Could not reach ${label}. Check the domain and that it is online.`)
    }
    if (!res.ok) {
        throw new Error(`Discovery on ${label} failed (HTTP ${res.status}).`)
    }
    const info = (await res.json()) as ResolverInfo
    return {...info, is_resolver: !!info.is_resolver, api_url: normalizeBase(info.api_url)}
}

/**
 * Resolve `@username:instance` to the backend it should talk to, and learn whether the instance is
 * resolver-fronted. One bootstrap call (`/info`); when a resolver exists, one more direct
 * `/archypix-resolver/resolve` call at the instance.
 */
export async function resolveConnection(username: string, instance: string): Promise<ResolvedConnection> {
    const info = await getResolverInfo(instance)
    if (!info.is_resolver) {
        // Standalone backend: nothing to resolve, `api_url` is the backend itself.
        return {backendUrl: info.api_url, isResolver: false, resolverUrl: null}
    }
    const backendUrl = await resolveViaResolver(username, instance)
    return {backendUrl, isResolver: true, resolverUrl: info.api_url}
}

/** Result of a best-effort identity existence check (feature 26 creator / share recipient). */
export type IdentityCheck = 'exists' | 'missing' | 'unreachable'

/**
 * Best-effort check that `@username:instance` names a real account, used to guide (not gate) the
 * contact autocomplete. The `/archypix-resolver/resolve` endpoint is served at the **same path** by
 * both a resolver and a standalone backend (feature 25), so it is hit directly — no `/info` bootstrap.
 * A `404` means the instance answered but has no such user → `missing`; any other failure — CORS,
 * network, a non-2xx that isn't 404, or a missing `backend_url` — means the instance itself couldn't
 * be reached → `unreachable`.
 */
export async function checkIdentityExists(username: string, instance: string): Promise<IdentityCheck> {
    try {
        const params = new URLSearchParams({user: username, domain: instance})
        const res = await fetch(`${originFor(instance)}/archypix-resolver/resolve?${params.toString()}`, {
            headers: {Accept: 'application/json'},
        })
        if (res.status === 404) return 'missing'
        if (!res.ok) return 'unreachable'
        const body = (await res.json()) as { backend_url?: string }
        return body.backend_url ? 'exists' : 'unreachable'
    } catch {
        return 'unreachable'
    }
}

/** Hit the resolver's `/archypix-resolver/resolve` directly at `instance`. */
async function resolveViaResolver(username: string, instance: string): Promise<string> {
    const params = new URLSearchParams({user: username, domain: instance})
    const url = `${originFor(instance)}/archypix-resolver/resolve?${params.toString()}`
    let res: Response
    try {
        res = await fetch(url, {headers: {Accept: 'application/json'}})
    } catch {
        throw new Error(`Could not reach ${instance}. Check the domain and that it is online.`)
    }
    if (res.status === 404) {
        throw new Error(`No account @${username}:${instance} found on this instance.`)
    }
    if (!res.ok) {
        throw new Error(`Resolving @${username}:${instance} failed (HTTP ${res.status}).`)
    }
    const body = (await res.json()) as { backend_url?: string }
    if (!body.backend_url) {
        throw new Error(`Resolver on ${instance} did not return a backend_url.`)
    }
    return normalizeBase(body.backend_url)
}
