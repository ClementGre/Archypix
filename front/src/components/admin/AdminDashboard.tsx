import type {ReactNode} from 'react'
import {TabLink} from '@/components/common/AppLink'
import {Tabs, TabsContent, TabsList, TabsTrigger} from '@/components/ui/tabs'
import {OverviewTab} from '@/components/admin/OverviewTab'
import {UsersTab} from '@/components/admin/UsersTab'
import {JobsTab} from '@/components/admin/JobsTab'
import {SharesTab} from '@/components/admin/SharesTab'
import {SettingsTab} from '@/components/admin/SettingsTab'
import {RoutinesPanel} from '@/components/admin/RoutinesPanel'
import {RateLimitsTab} from '@/components/admin/RateLimitsTab'
import {InvitesTab} from '@/components/admin/InvitesTab'
import {useUrlTab} from '@/hooks/useUrlTab'

const TAB_LIST = 'inline-flex h-auto flex-wrap items-center justify-start gap-1 rounded-md bg-muted p-1'

export interface AdminTab {
    value: string
    label: string
    content: ReactNode
}

const TABS: AdminTab[] = [
    {value: 'overview', label: 'Overview', content: <OverviewTab/>},
    {value: 'users', label: 'Users', content: <UsersTab/>},
    {value: 'jobs', label: 'Jobs', content: <JobsTab/>},
    {value: 'shares', label: 'Shares & Federation', content: <SharesTab/>},
    {value: 'settings', label: 'Settings', content: <SettingsTab/>},
    {value: 'routines', label: 'Routines', content: <RoutinesPanel/>},
    {value: 'rate-limits', label: 'Rate limiting', content: <RateLimitsTab/>},
]
const INVITES: AdminTab = {value: 'invites', label: 'Invites', content: <InvitesTab/>}

/**
 * The full single-instance admin surface, transport-agnostic (feature 24 §5): the enclosing
 * `AdminClientProvider` decides whether these tabs hit the user's own backend (`/admin`) or a proxied
 * fleet backend. Invites are user-auth (not proxied), so the fleet drill-down omits that tab and passes
 * `extraTabs` (e.g. a resolver-side capacity/heartbeat tab), shown first, so nothing resolver-specific
 * leaks into the shared dashboard.
 */
export function AdminDashboard({showInvites = true, extraTabs = [], urlTab = false}: {
    showInvites?: boolean
    extraTabs?: AdminTab[]
    /** Hold the active tab in the URL, when the dashboard is the page. */
    urlTab?: boolean
}) {
    const tabs = [...extraTabs, ...TABS, ...(showInvites ? [INVITES] : [])]
    const inUrl = useUrlTab(tabs.map((t) => t.value))
    const Trigger = urlTab ? TabLink : TabsTrigger

    return (
        <Tabs {...(urlTab ? inUrl : {defaultValue: tabs[0].value})}>
            <TabsList className={TAB_LIST}>
                {tabs.map(({value, label}) => <Trigger key={value} value={value}>{label}</Trigger>)}
            </TabsList>
            {tabs.map(({value, content}) => <TabsContent key={value} value={value} className="mt-6">{content}</TabsContent>)}
        </Tabs>
    )
}
