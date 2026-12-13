import {create} from 'zustand'
import {getActiveInstance, setActiveInstance} from '@/lib/constants'

export interface AuthUser {
    id: string
    username: string
    email: string
    display_name: string
    is_admin: boolean
}

interface AuthState {
    user: AuthUser | null
    accessToken: string | null
    refreshToken: string | null
    /** Resolved backend base URL (scheme + host) for the logged-in user. */
    backendUrl: string | null
    /** The user's global/identity domain (the part after ':' in @user:domain). */
    instance: string | null
    /** Whether the user's instance is fronted by a resolver (⇒ a fleet dashboard exists, feature 25). */
    isResolver: boolean
    /** The resolver's `api_url` (`…/archypix-resolver`) for the user's instance, when `isResolver`. */
    resolverUrl: string | null

    setSession: (s: {
        accessToken: string
        refreshToken: string
        backendUrl: string
        instance: string
        isResolver: boolean
        resolverUrl: string | null
    }) => void
    setTokens: (t: { accessToken: string; refreshToken: string }) => void
    setUser: (user: AuthUser | null) => void
    clear: () => void
}

/** One session per instance (feature 42 §8.2): `{ sessions: { [instance]: Persisted } }`. The public
 *  website shares the origin and may read `sessions[domain].user`, so this shape is a contract. */
const LS_KEY = 'archypix_auth'

type Persisted = Pick<AuthState, 'user' | 'accessToken' | 'refreshToken' | 'backendUrl' | 'instance' | 'isResolver' | 'resolverUrl'>

type Stored = { sessions: Record<string, Persisted> }

const EMPTY: Persisted = {
    user: null,
    accessToken: null,
    refreshToken: null,
    backendUrl: null,
    instance: null,
    isResolver: false,
    resolverUrl: null,
}

function readAll(): Stored {
    try {
        const raw = JSON.parse(localStorage.getItem(LS_KEY) ?? 'null')
        if (raw?.sessions) return raw as Stored
        // A single session from before feature 42: migrated in storage too, the website reads the new shape.
        if (raw?.instance) {
            const migrated: Stored = {sessions: {[raw.instance]: {...EMPTY, ...raw}}}
            writeAll(migrated)
            return migrated
        }
    } catch {
        // ignore malformed storage
    }
    return {sessions: {}}
}

function writeAll(stored: Stored) {
    try {
        localStorage.setItem(LS_KEY, JSON.stringify(stored))
    } catch {
        // localStorage may be unavailable (private mode); the session lasts this page.
    }
}

/** The session of this tab's instance. */
function load(): Persisted {
    return {...EMPTY, ...readAll().sessions[getActiveInstance()]}
}

function persist(state: AuthState) {
    const {user, accessToken, refreshToken, backendUrl, instance, isResolver, resolverUrl} = state
    if (!instance) return
    const stored = readAll()
    stored.sessions[instance] = {user, accessToken, refreshToken, backendUrl, instance, isResolver, resolverUrl}
    writeAll(stored)
}

export const useAuthStore = create<AuthState>((set, get) => ({
    ...load(),

    setSession: ({accessToken, refreshToken, backendUrl, instance, isResolver, resolverUrl}) => {
        setActiveInstance(instance)
        set({accessToken, refreshToken, backendUrl, instance, isResolver, resolverUrl})
        persist(get())
    },
    setTokens: ({accessToken, refreshToken}) => {
        set({accessToken, refreshToken})
        persist(get())
    },
    setUser: (user) => {
        set({user})
        persist(get())
    },
    clear: () => {
        const stored = readAll()
        delete stored.sessions[get().instance ?? getActiveInstance()]
        writeAll(stored)
        set(EMPTY)
    },
}))
