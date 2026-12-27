import {CheckCheck, Download, FlipHorizontal2, Loader2, SlidersHorizontal, X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {FloatingBar} from '@/components/photos/FloatingBar'
import {usePictureSource} from '@/components/photos/pictureSource'
import {type SelectionScope, toApiSelection, useSelectionStore} from '@/stores/selection'
import {useDownloadStore} from '@/stores/download'
import {useUIStore} from '@/stores/ui'
import {useSelectionCount} from '@/hooks/useAggregate'
import {useIsMobile} from '@/hooks/useMediaQuery'

/**
 * Floating selection bar (§7): shown on desktop **and** mobile whenever more than one picture is
 * selected. Carries the resolved count, Select-all / Invert over `scope`, Clear, and a
 * Batch-actions button that surfaces the right (multi-select) panel.
 */
export function SelectionActionBar({scope, collapsedGroups = 0, partial = false}: {
    /** The view's query, or the loaded ids where there is no set to adopt (public share, search). */
    scope: SelectionScope
    /** Subtag blocks the query covers but the grid is not showing (feature 35 §7). */
    collapsedGroups?: number
    /** `scope` is the loaded ids and more pages exist: Select all stops at what is loaded. */
    partial?: boolean
}) {
    const query = useSelectionStore((s) => s.query)
    const includeIds = useSelectionStore((s) => s.includeIds)
    const excludeIds = useSelectionStore((s) => s.excludeIds)
    const clear = useSelectionStore((s) => s.clear)
    const invert = useSelectionStore((s) => s.invert)
    const selectAll = useSelectionStore((s) => s.selectAll)

    const setRightOpen = useUIStore((s) => s.setRightOpen)
    const rightSidebarOpen = useUIStore((s) => s.rightSidebarOpen)
    const openMobileDrawer = useUIStore((s) => s.openMobileDrawer)
    const mobileDrawer = useUIStore((s) => s.mobileDrawer)
    const isMobile = useIsMobile()

    const {count, loading} = useSelectionCount()
    const {canDownload, downloadMany} = usePictureSource()
    const askDownload = useDownloadStore((s) => s.ask)

    const doSelectAll = () => selectAll(scope)
    const doInvert = () => invert(scope)

    // Show only for a genuine multi-selection. A single explicit picture uses the detail panel.
    const isSingle = query === null && includeIds.length === 1 && excludeIds.length === 0
    const hasSelection = query !== null || includeIds.length > 0
    if (!hasSelection || isSingle) return null
    // On mobile, hide while the drawer is open so it doesn't sit under the overlay.
    if (isMobile && mobileDrawer !== null) return null

    const openBatch = () => {
        if (isMobile) openMobileDrawer('right')
        else setRightOpen(true)
    }
    // On desktop the right panel is already docked open when `rightSidebarOpen` — no need for the
    // button. On mobile (drawer model) it's always useful.
    const showBatchButton = isMobile || !rightSidebarOpen

    return (
        <FloatingBar>
            <div className="pointer-events-auto flex items-center whitespace-nowrap gap-1 rounded-full border border-border bg-card/95 p-1 shadow-lg backdrop-blur">
                <span className="flex items-center gap-1 px-2 text-sm font-medium tabular-nums">
                    {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : count ?? '?'}
                    <span className="hidden font-normal text-muted-foreground sm:inline">selected</span>
                    {/* The query covers the subtree, not the visible set (feature 35 §7). */}
                    {query !== null && collapsedGroups > 0 && (
                        <span className="hidden font-normal text-muted-foreground lg:inline">
                            — includes {collapsedGroups} collapsed group{collapsedGroups === 1 ? '' : 's'}
                        </span>
                    )}
                </span>
                <Button variant="ghost" size="sm" className="gap-1.5 rounded-full" onClick={doSelectAll}>
                    <CheckCheck className="h-4 w-4"/> Select all
                    {partial && Array.isArray(scope) && (
                        <span className="font-normal text-muted-foreground">({scope.length} loaded)</span>
                    )}
                </Button>
                {
                    <Button variant="ghost" size="sm" className="gap-1.5 rounded-full" onClick={doInvert}
                            title="Invert selection">
                        <FlipHorizontal2 className="h-4 w-4"/>
                        <span className="hidden sm:inline">Invert</span>
                    </Button>
                }
                {canDownload && (
                    <Button variant="ghost" size="sm" className="gap-1.5 rounded-full" title="Download the selection as a zip"
                            onClick={() => askDownload('Photos', downloadMany(toApiSelection({query, includeIds, excludeIds})))}>
                        <Download className="h-4 w-4"/>
                        <span className="hidden sm:inline">Download</span>
                    </Button>
                )}
                {showBatchButton && (
                    <Button size="sm" className="gap-1.5 rounded-full" onClick={openBatch}>
                        <SlidersHorizontal className="h-4 w-4"/>
                        <span className="hidden sm:inline">Batch actions</span>
                    </Button>
                )}
                <Button variant="ghost" size="icon" className="h-8 w-8 rounded-full" onClick={clear} aria-label="Clear selection">
                    <X className="h-4 w-4"/>
                </Button>
            </div>
        </FloatingBar>
    )
}
