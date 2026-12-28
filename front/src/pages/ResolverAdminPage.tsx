import {useEffect, useState} from 'react'
import {useQueryClient} from '@tanstack/react-query'
import {ArrowUpRight, LogOut, Network, RefreshCw} from 'lucide-react'
import {AppLink, TabLink} from '@/components/common/AppLink'
import {Tabs, TabsContent, TabsList} from '@/components/ui/tabs'
import {Button} from '@/components/ui/button'
import {Switch} from '@/components/ui/switch'
import {ResolverLogin} from '@/components/resolver/ResolverLogin'
import {ResolverBackendsTab} from '@/components/resolver/ResolverBackendsTab'
import {ResolverUsersTab} from '@/components/resolver/ResolverUsersTab'
import {ResolverConfigMatrixTab} from '@/components/resolver/ResolverConfigMatrixTab'
import {ResolverSettingsTab} from '@/components/resolver/ResolverSettingsTab'
import {ResolverRoutinesTab} from '@/components/resolver/ResolverRoutinesTab'
import {ResolverInvitesTab} from '@/components/resolver/ResolverInvitesTab'
import {OpenRegistrationNotice} from '@/components/admin/OpenRegistrationNotice'
import {StatusMessage} from '@/components/layout/StatusMessage'
import {useResolverSession, useResolverSettings} from '@/hooks/useResolverAdmin'
import {useResolverAuthStore} from '@/stores/resolverAuth'
import {useUrlTab} from '@/hooks/useUrlTab'
import {useAuthStore} from '@/stores/auth'
import {refresh as refreshSession} from '@/api/resolverAdmin'
import {GLOBAL_DOMAIN} from '@/lib/constants'

const TABS = ['backends', 'users', 'matrix', 'settings', 'routines', 'invites']
const AUTO_REFRESH_MS = 15_000
const TAB_LIST = 'inline-flex h-auto flex-wrap items-center justify-start gap-1 rounded-md bg-muted p-1'

/** Refresh the operator session shortly before it expires so a long-open tab never gets kicked out. */
function useSessionKeepAlive() {
    const expiresAt = useResolverAuthStore((s) => s.expiresAt)
    const refreshToken = useResolverAuthStore((s) => s.refreshToken)
    useEffect(() => {
        if (!expiresAt || !refreshToken) return
        const delay = Math.max(5_000, expiresAt - Date.now() - 60_000)
        const t = setTimeout(async () => {
            try {
                useResolverAuthStore.getState().setSession(await refreshSession(refreshToken))
            } catch {
                // The 401 interceptor handles a hard expiry; nothing to do here.
            }
        }, delay)
        return () => clearTimeout(t)
    }, [expiresAt, refreshToken])
}

/** The resolver decides who registers across the fleet, so this shows on every tab. */
function FleetRegistrationNotice({onShow}: { onShow: () => void }) {
    return <OpenRegistrationNotice fields={useResolverSettings().data} onShow={onShow}/>
}

export default function ResolverAdminPage() {
    const session = useResolverSession()
    useSessionKeepAlive()
    const clear = useResolverAuthStore((s) => s.clear)
    const queryClient = useQueryClient()
    const user = useAuthStore((s) => s.user)
    const instance = useAuthStore((s) => s.instance)
    const resolverUrl = useResolverAuthStore((s) => s.resolverUrl)
    const tab = useUrlTab(TABS)
    const [autoRefresh, setAutoRefresh] = useState(true)

    // Show the connected resolver's host (feature 25 lets an operator target any resolver).
    let resolverLabel = GLOBAL_DOMAIN
    try {
        if (resolverUrl) resolverLabel = new URL(resolverUrl).host
    } catch {
        // keep the fallback
    }

    // Require a chosen resolver too (feature 25): a session persisted before a resolver was selected
    // would otherwise fire queries with no base URL. Re-login sets `resolverUrl`.
    if (!session || !resolverUrl) return <ResolverLogin/>

    const interval: number | false = autoRefresh ? AUTO_REFRESH_MS : false

    const signOut = () => {
        clear()
        queryClient.removeQueries({queryKey: ['resolverAdmin']})
    }

    return (
        <div className="h-full min-h-dvh overflow-y-auto bg-background px-6 py-4">
            <div className="mx-auto max-w-6xl space-y-4">
                {/* Compact header */}
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                    <h1 className="flex items-center gap-1.5 text-base font-semibold">
                        <Network className="h-4 w-4 text-primary"/>
                        Fleet
                        <span className="text-xs font-normal text-muted-foreground">{resolverLabel}</span>
                    </h1>
                    <label className="ml-auto flex items-center gap-1.5 text-xs text-muted-foreground">
                        <Switch checked={autoRefresh} onCheckedChange={setAutoRefresh}/>
                        Auto-refresh
                    </label>
                    <Button variant="ghost" size="icon" className="h-8 w-8" title="Refresh (clear cache)" aria-label="Refresh"
                            onClick={() => queryClient.invalidateQueries({queryKey: ['resolverAdmin']})}>
                        <RefreshCw className="h-4 w-4"/>
                    </Button>
                    {user?.is_admin && (
                        <Button asChild variant="outline" size="sm" className="h-8 gap-1.5"
                                title={`Back to ${instance ?? 'your'} admin dashboard`}>
                            <AppLink to="/admin">
                                <ArrowUpRight className="h-3.5 w-3.5"/>
                                {instance ?? 'Admin'}
                            </AppLink>
                        </Button>
                    )}
                    <Button variant="ghost" size="sm" className="h-8 gap-1.5 text-destructive" onClick={signOut}>
                        <LogOut className="h-4 w-4"/>
                        Sign out
                    </Button>
                </div>

                <FleetRegistrationNotice onShow={() => tab.onValueChange('settings')}/>

                <Tabs {...tab}>
                    <TabsList className={TAB_LIST}>
                        <TabLink value="backends">Backends</TabLink>
                        <TabLink value="users">Users</TabLink>
                        <TabLink value="matrix">Config matrix</TabLink>
                        <TabLink value="settings">Settings</TabLink>
                        <TabLink value="routines">Routines</TabLink>
                        <TabLink value="invites">Invites</TabLink>
                    </TabsList>
                    <TabsContent value="backends" className="mt-6"><ResolverBackendsTab refetchInterval={interval}/></TabsContent>
                    <TabsContent value="users" className="mt-6"><ResolverUsersTab refetchInterval={interval}/></TabsContent>
                    <TabsContent value="matrix" className="mt-6"><ResolverConfigMatrixTab/></TabsContent>
                    <TabsContent value="settings" className="mt-6"><ResolverSettingsTab resolver={resolverLabel}/></TabsContent>
                    <TabsContent value="routines" className="mt-6"><ResolverRoutinesTab refetchInterval={interval}/></TabsContent>
                    <TabsContent value="invites" className="mt-6"><ResolverInvitesTab/></TabsContent>
                </Tabs>
            </div>
            {/* No status bar here. */}
            <StatusMessage className="fixed bottom-4 left-1/2 z-40 max-w-[90%] -translate-x-1/2 py-1.5 text-xs shadow-lg"/>
        </div>
    )
}
