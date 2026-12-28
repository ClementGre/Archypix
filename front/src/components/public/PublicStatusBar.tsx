import {Images} from 'lucide-react'
import {Downloads} from '@/components/layout/Downloads'
import {StatusMessage} from '@/components/layout/StatusMessage'
import {ThumbnailSizeSlider} from '@/components/photos/ThumbnailSizeSlider'
import {useSelectionStore} from '@/stores/selection'
import {usePublicShare} from '@/components/public/context'

/** Thin public-share footer: a short share spec on the left, the shared zoom slider on the right. */
export function PublicStatusBar() {
    const {meta} = usePublicShare()
    const selectedCount = useSelectionStore((s) => s.includeIds.length)
    const perms = meta.permissions
    const spec = [
        meta.view_only ? 'view-only' : 'originals allowed',
        perms.allow_upload ? 'uploads open' : null,
    ]
        .filter(Boolean)
        .join(' · ')

    return (
        <footer
            className="sticky bottom-0 z-10 flex h-[calc(1.75rem+env(safe-area-inset-bottom))] shrink-0 items-center gap-3 border-t border-border bg-sidebar px-3 pb-[env(safe-area-inset-bottom)] whitespace-nowrap text-[11px] text-muted-foreground">
            <span className="flex min-w-0 flex-auto items-center gap-1.5" title={meta.name}>
                <Images className="h-3 w-3 shrink-0"/>
                <span className="truncate">
                    {meta.picture_count} photo{meta.picture_count === 1 ? '' : 's'}
                    {spec && ` · ${spec}`}
                </span>
            </span>
            <StatusMessage/>
            <div className="flex items-center gap-3">
                <Downloads/>
                {selectedCount > 0 && <span className="hidden font-medium text-foreground tabular-nums md:inline">{selectedCount} selected</span>}
                <ThumbnailSizeSlider/>
            </div>
        </footer>
    )
}
