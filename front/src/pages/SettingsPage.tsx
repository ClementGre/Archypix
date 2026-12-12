import type {ComponentType} from 'react'
import {useSearchParams} from 'react-router-dom'
import {Eye, HardDrive, Sparkles, Ticket, UserCog} from 'lucide-react'
import {Tabs, TabsContent, TabsList, TabsTrigger} from '@/components/ui/tabs'
import {AccountTab} from '@/components/settings/AccountTab'
import {DisplayTab} from '@/components/settings/DisplayTab'
import {OrganisationTab} from '@/components/settings/OrganisationTab'
import {StorageTab} from '@/components/settings/StorageTab'
import {InvitesSettingsTab} from '@/components/settings/InvitesSettingsTab'

const TABS: { value: string; label: string; icon: ComponentType<{ className?: string }>; Content: ComponentType }[] = [
    {value: 'account', label: 'Account', icon: UserCog, Content: AccountTab},
    {value: 'display', label: 'Display', icon: Eye, Content: DisplayTab},
    {value: 'organisation', label: 'Organisation', icon: Sparkles, Content: OrganisationTab},
    {value: 'storage', label: 'Storage', icon: HardDrive, Content: StorageTab},
    {value: 'invites', label: 'Invites', icon: Ticket, Content: InvitesSettingsTab},
]

export default function SettingsPage() {
    const [params, setParams] = useSearchParams()
    const tab = TABS.some((t) => t.value === params.get('tab')) ? params.get('tab')! : TABS[0].value

    return (
        // Panes scroll on md+ only, like the other list/detail pages.
        <Tabs value={tab} onValueChange={(v) => setParams({tab: v}, {replace: true})} orientation="vertical"
              className="flex flex-col md:h-full md:flex-row">
            <div className="shrink-0 space-y-3 border-b bg-sidebar p-4 md:w-56 md:overflow-y-auto md:border-b-0 md:border-r">
                <h1 className="text-base font-semibold">Settings</h1>
                <TabsList className="flex h-auto w-full flex-wrap justify-start gap-1 bg-transparent p-0 md:flex-col md:items-stretch">
                    {TABS.map(({value, label, icon: Icon}) => (
                        <TabsTrigger key={value} value={value}
                                     className="justify-start gap-2 px-3 py-2 data-[state=inactive]:hover:bg-muted data-[state=inactive]:hover:text-foreground data-[state=active]:bg-primary/10 data-[state=active]:text-primary data-[state=active]:shadow-none">
                            <Icon className="h-4 w-4"/>{label}
                        </TabsTrigger>
                    ))}
                </TabsList>
            </div>
            <div className="min-w-0 flex-1 p-4 sm:p-6 md:overflow-y-auto">
                {/* Kept mounted so a draft survives switching tabs. */}
                {TABS.map(({value, Content}) => (
                    <TabsContent key={value} value={value} forceMount
                                 className="mx-auto mt-0 max-w-2xl space-y-10 data-[state=inactive]:hidden">
                        <Content/>
                    </TabsContent>
                ))}
            </div>
        </Tabs>
    )
}
