import {useLocation} from 'react-router-dom'
import {TERMS} from '@/lib/terms'
import {HardDrive, Images, Wand2} from 'lucide-react'
import {isGalleryPath, useGalleryParams} from '@/hooks/useGalleryParams'
import {useSelectionCount} from '@/hooks/useAggregate'
import {useTaggingServices} from '@/hooks/useTaggingServices'
import {useTagNames} from '@/hooks/useTags'
import {useStorage} from '@/hooks/useSettings'
import {AppLink} from '@/components/common/AppLink'
import {StorageBar} from '@/components/StorageBar'
import {ThumbnailSizeSlider} from '@/components/photos/ThumbnailSizeSlider'
import {formatBytes} from '@/lib/utils'
import {displayPath} from '@/lib/tagTree'
import {ActivityStatus} from './ActivityStatus'
import {DemoStatus} from './DemoStatus'
import {Downloads} from './Downloads'
import {HistoryMenu} from './HistoryMenu'
import {StatusMessage} from './StatusMessage'

/** Thin footer with user/storage stats, the current view, selection, and the thumbnail-size slider. */
export function StatusBar() {
    const {pathname} = useLocation()
    const isGallery = isGalleryPath(pathname)

    const {params} = useGalleryParams()
    const {count: selectedCount} = useSelectionCount()
    const {data: services} = useTaggingServices()
    const {data: storage} = useStorage()
    const names = useTagNames()

    const used = storage?.used_bytes ?? 0
    const quota = storage?.quota_bytes ?? null
    const storagePct =
        quota && quota > 0 ? Math.min(100, Math.round((used / quota) * 100)) : 0
    const storageTitle =
        quota && quota > 0
            ? `Storage: ${formatBytes(used)} of ${formatBytes(quota)} used (${storagePct}%)`
            : `Storage: ${formatBytes(used)} used (unlimited)`
    const viewLabel = params.tag ? displayPath(params.tag, names) : 'All photos'

    return (
        <footer
            className="sticky bottom-0 z-10 shrink-0 border-t border-border bg-sidebar pb-[env(safe-area-inset-bottom)] text-[11px] text-muted-foreground">
            <DemoStatus className="demo-row flex h-6 border-b border-border px-3 md:hidden"/>
            <div className="relative flex h-7 items-center gap-3 px-3 whitespace-nowrap">
                {/* Storage usage (feature 22): segmented bar (originals/versions/trashed). Quota total only shown when set. */}
                <AppLink
                    to="/settings?tab=storage"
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
                                className="w-20 rounded-full max-md:w-12"
                            />
                            {quota && quota > 0 && <span className="tabular-nums">{formatBytes(quota)}</span>}
                        </>
                    )}
                </AppLink>

                <AppLink
                    to="/tagging"
                    className="hidden items-center gap-1 transition-colors hover:text-foreground sm:flex"
                    title={TERMS.automations}
                >
                    <Wand2 className="h-3 w-3"/>
                    <span className="tabular-nums">{services?.length ?? 0}</span> {TERMS.automations.toLowerCase()}
                </AppLink>

                <div className="flex h-full min-w-0 flex-1 items-center gap-3">
                    <ActivityStatus/>
                    <Downloads/>
                    <DemoStatus className="hidden shrink-0 md:flex"/>
                    <StatusMessage/>
                </div>

                <div className="flex items-center gap-3">
                    <HistoryMenu/>
                    {isGallery && (
                        <span className="hidden items-center gap-1 sm:flex" title="Current view">
                            <Images className="h-3 w-3"/>
                            <span className="max-w-[14rem] truncate">{viewLabel}</span>
                        </span>
                    )}
                    {isGallery && !!selectedCount && (
                        <span className="hidden font-medium text-foreground tabular-nums md:inline">{selectedCount} selected</span>
                    )}
                    {isGallery && <ThumbnailSizeSlider/>}
                </div>
            </div>
        </footer>
    )
}
