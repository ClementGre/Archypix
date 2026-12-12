import {useLocation, useNavigate} from 'react-router-dom'
import {TERMS} from '@/lib/terms'
import {HardDrive, Images, Wand2} from 'lucide-react'
import {isGalleryPath, useGalleryParams} from '@/hooks/useGalleryParams'
import {useSelectionCount} from '@/hooks/useAggregate'
import {useTaggingServices} from '@/hooks/useTaggingServices'
import {useStorage} from '@/hooks/useSettings'
import {StorageBar} from '@/components/StorageBar'
import {MlStatusChip} from '@/components/grouping/MlProgress'
import {ThumbnailSizeSlider} from '@/components/photos/ThumbnailSizeSlider'
import {formatBytes, TagPath} from '@/lib/utils'

/** Thin footer with user/storage stats, the current view, selection, and the thumbnail-size slider. */
export function StatusBar() {
    const {pathname} = useLocation()
    const navigate = useNavigate()
    const isGallery = isGalleryPath(pathname)

    const {params} = useGalleryParams()
    const {count: selectedCount} = useSelectionCount()
    const {data: services} = useTaggingServices()
    const {data: storage} = useStorage()

    const used = storage?.used_bytes ?? 0
    const quota = storage?.quota_bytes ?? null
    const storagePct =
        quota && quota > 0 ? Math.min(100, Math.round((used / quota) * 100)) : 0
    const storageTitle =
        quota && quota > 0
            ? `Storage: ${formatBytes(used)} of ${formatBytes(quota)} used (${storagePct}%)`
            : `Storage: ${formatBytes(used)} used (unlimited)`
    const viewLabel = params.tag ? TagPath.toDisplay(params.tag) : 'All photos'

    return (
        <footer
            className="sticky bottom-0 z-10 box-content flex h-7 shrink-0 items-center gap-3 border-t border-border bg-sidebar px-3 pb-[env(safe-area-inset-bottom)] text-[11px] text-muted-foreground">
            {/* Storage usage (feature 22): segmented bar (originals/versions/trashed). Quota total only shown when set. */}
            <button
                onClick={() => navigate('/settings?tab=storage')}
                className="flex items-center gap-1.5 transition-colors hover:text-foreground"
                title={storageTitle}
            >
                <HardDrive className="h-3 w-3"/>
                <span className="tabular-nums">{formatBytes(used)}</span>
                {storage && (
                    <>
                        <StorageBar
                            breakdown={storage.breakdown}
                            quotaBytes={quota}
                            usedBytes={used}
                            className="w-20 rounded-full"
                        />
                        {quota && quota > 0 && <span className="tabular-nums">{formatBytes(quota)}</span>}
                    </>
                )}
            </button>

            <button
                onClick={() => navigate('/tagging')}
                className="hidden items-center gap-1 transition-colors hover:text-foreground sm:flex"
                title={TERMS.automations}
            >
                <Wand2 className="h-3 w-3"/>
                <span className="tabular-nums">{services?.length ?? 0}</span> services
            </button>

            <MlStatusChip/>

            <div className="ml-auto flex items-center gap-3">
                {isGallery && (
                    <span className="hidden items-center gap-1 sm:flex" title="Current view">
                        <Images className="h-3 w-3"/>
                        <span className="max-w-[14rem] truncate">{viewLabel}</span>
                    </span>
                )}
                {isGallery && selectedCount > 0 && (
                    <span className="font-medium text-foreground tabular-nums">{selectedCount} selected</span>
                )}
                {isGallery && <ThumbnailSizeSlider/>}
            </div>
        </footer>
    )
}
