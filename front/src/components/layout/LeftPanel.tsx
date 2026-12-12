import {FolderTree, Inbox, Send, Tag} from 'lucide-react'
import {TERMS} from '@/lib/terms'
import {Tabs, TabsContent, TabsList, TabsTrigger} from '@/components/ui/tabs'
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
    const {params, update} = useGalleryParams()

    return (
        <Tabs
            value={params.panel}
            onValueChange={(v) => update({panel: v as LeftPanelTab})}
            className="flex h-full min-h-0 flex-col gap-0"
        >
                <TabsList className="grid w-full grid-cols-4 rounded-none border-b border-border bg-transparent p-1" data-tour="left-tabs">
                    {TABS.map(({value, label, icon: Icon}) => (
                        <TabsTrigger key={value} value={value} title={label} aria-label={label} className="px-0">
                            <Icon className="h-4 w-4"/>
                        </TabsTrigger>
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
