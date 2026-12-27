// Frontend configuration, derived from Vite env vars (see .env.example).
// The app is "federated": it talks directly to the backend resolved for the
// logged-in user via /archypix-resolver/{info,resolve}, not a single fixed API base URL.

// window.__ENV__ (see public/env.js) is populated at container startup, taking
// precedence over import.meta.env which is baked in at build time.
function readEnv(key: keyof NonNullable<Window['__ENV__']>): string | undefined {
    return window.__ENV__?.[key] || import.meta.env[key]
}

/** The app's root URL, under whatever path prefix `<base href>` declares (feature 41 §5.1).
 *  `document.baseURI`, not `import.meta.env.BASE_URL`, which is `./` in the relative build. */
export const APP_BASE = new URL('.', document.baseURI)

/** `APP_BASE`'s path for the router: `/app` under a prefix, `/` at the root. */
export const ROUTER_BASENAME = APP_BASE.pathname.replace(/\/$/, '') || '/'

/** Default global/identity domain — the part after ':' in @user:domain handles. */
export const GLOBAL_DOMAIN = readEnv('VITE_GLOBAL_DOMAIN') || 'archypix.test'

/** Whether to reach the global domain (and resolved backends) over HTTPS. */
export const USE_HTTPS = (readEnv('VITE_USE_HTTPS') || 'false').toLocaleLowerCase() === 'true'

export const SCHEME = USE_HTTPS ? 'https' : 'http'

/** This build's version (`package.json`, plus the commit when built with `GIT_SHA`). */
export const APP_VERSION = __APP_VERSION__

/** Build a scheme://host origin for a bare domain using the configured scheme. */
export function originFor(domain: string): string {
    return `${SCHEME}://${domain}`
}

export const MENU_LINK_ICONS = ['globe', 'credit-card', 'book', 'external-link'] as const

export interface MenuLink {
    label: string
    /** Absolute; a relative `VITE_MENU_LINKS` url is resolved against the origin, not `APP_BASE`. */
    url: string
    icon: (typeof MENU_LINK_ICONS)[number]
}

/** Links out of the app (user menu, login footer), from the `VITE_MENU_LINKS` JSON array. */
export const MENU_LINKS: MenuLink[] = parseMenuLinks(readEnv('VITE_MENU_LINKS'))

function parseMenuLinks(raw: string | undefined): MenuLink[] {
    if (!raw?.trim()) return []
    let entries: unknown
    try {
        entries = JSON.parse(raw)
    } catch {
        console.warn('VITE_MENU_LINKS is not valid JSON; ignored')
        return []
    }
    if (!Array.isArray(entries)) {
        console.warn('VITE_MENU_LINKS is not a JSON array; ignored')
        return []
    }
    return entries.flatMap((entry: unknown) => {
        const {label, url, icon} = (entry ?? {}) as Record<string, unknown>
        const href = typeof url === 'string' ? safeUrl(url) : null
        if (typeof label !== 'string' || !label || !href) {
            console.warn('VITE_MENU_LINKS: ignored invalid entry', entry)
            return []
        }
        const known = MENU_LINK_ICONS.find((i) => i === icon)
        if (icon !== undefined && !known) console.warn(`VITE_MENU_LINKS: unknown icon "${String(icon)}"`)
        return [{label, url: href, icon: known ?? 'external-link'}]
    })
}

/** http(s) only, so a config typo can't inject a `javascript:` link. */
function safeUrl(url: string): string | null {
    try {
        const parsed = new URL(url, window.location.origin)
        return parsed.protocol === 'http:' || parsed.protocol === 'https:' ? parsed.href : null
    } catch {
        return null
    }
}

/** The instance whose session tabs use; changed by logging in, never by editing a form. */
const INSTANCE_LS_KEY = 'archypix_instance'
/** What the login / register instance field holds in this tab, so both pages stay in sync. */
const FORM_INSTANCE_SS_KEY = 'archypix_form_instance'

function readStorage(storage: () => Storage, key: string): string | null {
    try {
        return storage().getItem(key)
    } catch {
        return null // storage may be unavailable (private mode)
    }
}

function writeStorage(storage: () => Storage, key: string, value: string | null): void {
    try {
        if (value) storage().setItem(key, value)
        else storage().removeItem(key)
    } catch {
        // storage may be unavailable (private mode); ignore.
    }
}

/** The instance whose session this tab uses: the last login's, else the global domain. */
export function getActiveInstance(): string {
    return readStorage(() => localStorage, INSTANCE_LS_KEY) || GLOBAL_DOMAIN
}

export function setActiveInstance(domain: string): void {
    // Only persist a real choice; the default global domain needs no storage.
    writeStorage(() => localStorage, INSTANCE_LS_KEY, domain && domain !== GLOBAL_DOMAIN ? domain : null)
}

/** The login / register instance field: what this tab last typed, else the active instance. */
export function getFormInstance(): string {
    return readStorage(() => sessionStorage, FORM_INSTANCE_SS_KEY) || getActiveInstance()
}

export function setFormInstance(domain: string): void {
    writeStorage(() => sessionStorage, FORM_INSTANCE_SS_KEY, domain)
}

/** Centralised TanStack Query keys, following the ['domain','list'|'detail',...] pattern. */
export const queryKeys = {
    pictures: (filters?: unknown) => ['pictures', filters] as const,
    picture: (id: string) => ['pictures', 'detail', id] as const,
    pictureJobs: (id: string) => ['pictures', 'jobs', id] as const,
    aggregate: (selection: unknown, sections: unknown, provenance: unknown) =>
        ['pictures', 'aggregate', selection, sections, provenance] as const,
    activity: () => ['activity'] as const,
    tags: () => ['tags', 'list'] as const,
    pictureTags: (id: string) => ['tags', 'detail', id] as const,
    taggingServices: () => ['tagging', 'list'] as const,
    taggingService: (id: string) => ['tagging', 'detail', id] as const,
    outgoingShares: () => ['shares', 'outgoing'] as const,
    incomingShares: () => ['shares', 'incoming'] as const,
    publicShares: () => ['shares', 'public'] as const,
    hierarchies: () => ['hierarchies', 'list'] as const,
    hierarchy: (id: string) => ['hierarchies', 'detail', id] as const,
    hierarchyTree: (id: string, path: string) => ['hierarchies', 'tree', id, path] as const,
    hierarchyBrowse: (id: string, path: string, filters?: unknown) =>
        ['hierarchies', 'browse', id, path, filters] as const,
    hierarchyWebdav: (id: string) => ['hierarchies', 'webdav', id] as const,
    // grouping models (feature 40); everything under `['grouping']` follows tag invalidation
    groupingModels: () => ['grouping', 'models'] as const,
    groupingModel: (id: string) => ['grouping', 'models', id] as const,
    modelGroups: (id: string) => ['grouping', 'groups', id] as const,
    modelSuggestions: (id: string) => ['grouping', 'suggestions', id] as const,
    modelPictures: (id: string, group: string | null, state: string, variant: string) =>
        ['grouping', 'pictures', id, group, state, variant] as const,
    mlStatus: () => ['grouping', 'ml-status'] as const,
    pictureFaces: (id: string) => ['grouping', 'faces', id] as const,
    settings: () => ['settings'] as const,
    instanceInfo: (origin: string) => ['instance-info', origin] as const,
    storage: () => ['storage'] as const,
    invites: () => ['invites'] as const,
    invitations: () => ['invitations'] as const,
    // admin (backend runtime config, feature 23/24)
    adminSettings: () => ['admin', 'settings'] as const,
    adminRoutines: () => ['admin', 'routines'] as const,
    adminInvites: () => ['admin', 'invites'] as const,
    adminInstanceHealth: () => ['admin', 'instance'] as const,
    adminStats: () => ['admin', 'stats'] as const,
    adminConsistency: () => ['admin', 'consistency'] as const,
    adminMl: () => ['admin', 'ml'] as const,
    adminUsers: () => ['admin', 'users'] as const,
    adminUserStats: (id: string) => ['admin', 'users', id, 'stats'] as const,
    adminUserShares: (id: string) => ['admin', 'users', id, 'shares'] as const,
    adminUserStorageAudit: (id: string) => ['admin', 'users', id, 'storage-audit'] as const,
    adminJobs: (params?: unknown) => ['admin', 'jobs', params] as const,
    adminStaleJobs: () => ['admin', 'jobs', 'stale'] as const,
    adminUnwrittenEdits: () => ['admin', 'pictures', 'unwritten-edits'] as const,
    adminIncompleteScan: () => ['admin', 'pictures', 'incomplete-scan'] as const,
    adminErroredShares: () => ['admin', 'shares', 'errored'] as const,
    adminFederationInstances: () => ['admin', 'federation', 'instances'] as const,
    adminRateLimits: () => ['admin', 'rate-limits'] as const,
    // resolver fleet admin (feature 24)
    resolverAdmin: {
        overview: () => ['resolverAdmin', 'overview'] as const,
        backends: () => ['resolverAdmin', 'backends'] as const,
        settings: () => ['resolverAdmin', 'settings'] as const,
        routines: () => ['resolverAdmin', 'routines'] as const,
        invites: () => ['resolverAdmin', 'invites'] as const,
        configMatrix: () => ['resolverAdmin', 'config-matrix'] as const,
        proxy: (backDomain: string, path: string) => ['resolverAdmin', 'proxy', backDomain, path] as const,
    },
}

/** For a field that is not the visitor's own login: browsers and password managers neither fill nor save it. */
export const NOT_A_LOGIN = {
    autoComplete: 'off',
    'data-bwignore': '',
    'data-1p-ignore': '',
    'data-lpignore': 'true',
}
