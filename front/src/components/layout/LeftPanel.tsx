import {FolderTree, Inbox, Send, Tag} from 'lucide-react'
import {TERMS} from '@/lib/terms'
import {TabLink} from '@/components/common/AppLink'
import {Tabs, TabsContent, TabsList} from '@/components/ui/tabs'
import {TagTree} from '@/components/tags/TagTree'
import {IncomingSharesList} from '@/components/shares/IncomingSharesList'
import {OutgoingSharesList} from '@/components/shares/OutgoingSharesList'
import {HierarchyPanel} from '@/components/hierarchies/HierarchyPanel'
import {type LeftPanelTab, useGalleryParams} from '@/hooks/useGalleryParams'

const TABS: { value: LeftPanelTab; label: string; icon: typeof Tag }[] = [
    {value: 'tags', label: 'Tags', icon: Tag},
    {value: 'incoming', label: TERMS.sharedWithMe, icon: Inbox},
    {value: 'outgoing', label: TERMS.sharedByMe, icon: Send},
    {value: 'hierarchies', label: TERMS.hierarchies, icon: FolderTree},
]

export function LeftPanel() {
    const {params, update, hrefFor} = useGalleryParams()

    return (
        <Tabs
            value={params.panel}
            onValueChange={(v) => update({panel: v as LeftPanelTab})}
            className="flex h-full min-h-0 flex-col gap-0"
        >
                <TabsList className="grid w-full grid-cols-4 rounded-none border-b border-border bg-transparent px-1 pb-0 pt-1" data-tour="left-tabs">
                    {TABS.map(({value, label, icon: Icon}) => (
                        <TabLink key={value} value={value} to={hrefFor({panel: value})} title={label} aria-label={label}
                                 className="relative h-full rounded-b-none px-0 data-[state=inactive]:hover:bg-muted data-[state=inactive]:hover:text-foreground after:absolute after:inset-x-0 after:-bottom-px after:h-0.5 after:bg-primary after:opacity-0 after:transition-opacity data-[state=active]:bg-primary/10 data-[state=active]:text-primary data-[state=active]:shadow-none data-[state=active]:after:opacity-100">
                            <Icon className="h-4 w-4"/>
                        </TabLink>
                    ))}
                </TabsList>

                <TabsContent value="tags" className="m-0 min-h-0 flex-1 overflow-hidden" data-tour="tag-tree">
                    <TagTree/>
                </TabsContent>
                <TabsContent value="incoming" className="m-0 min-h-0 flex-1 overflow-y-auto">
                    <IncomingSharesList/>
                </TabsContent>
                <TabsContent value="outgoing" className="m-0 min-h-0 flex-1 overflow-y-auto">
                    <OutgoingSharesList/>
                </TabsContent>
            <TabsContent value="hierarchies" className="m-0 min-h-0 flex-1 overflow-hidden">
                <HierarchyPanel/>
                </TabsContent>
            </Tabs>
    )
}
