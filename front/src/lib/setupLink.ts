export interface SetupLink {
    token: string
    /** Absent when only the token was pasted: the app's own instance is meant. */
    server?: string
}

/** Reads the setup link a backend prints (`…/setup#server=…&token=…`, feature 43 §5.1), its fragment, or the bare token. */
export function parseSetupLink(text: string): SetupLink | null {
    const s = text.trim()
    if (/^[\w-]{20,}$/.test(s)) return {token: s}
    const params = new URLSearchParams(s.slice(s.indexOf('#') + 1))
    const token = params.get('token')
    const server = params.get('server')
    if (!token) return null
    if (!server) return {token}
    try {
        const {protocol, origin, pathname} = new URL(server)
        return protocol === 'https:' || protocol === 'http:' ? {token, server: origin + pathname.replace(/\/+$/, '')} : null
    } catch {
        return null
    }
}
