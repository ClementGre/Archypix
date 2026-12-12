import {useNavigate} from 'react-router-dom'
import {History, HardDrive, Trash2} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {Skeleton} from '@/components/ui/skeleton'
import {NumberInput} from '@/components/ui/number-input'
import {STORAGE_SEGMENT_CLASS, StorageBar} from '@/components/StorageBar'
import {useStorage} from '@/hooks/useSettings'
import {cn, formatBytes} from '@/lib/utils'
import type {VersioningMode} from '@/lib/types'
import {useSettingsDraft} from '@/hooks/useSettingsDraft'
import {OptionRadio, SaveBar, SettingsSection} from './form'

const VERSIONING_OPTIONS: { value: VersioningMode; label: string; description: string }[] = [
    {value: 'none', label: 'No versioning', description: 'Never keep previous versions.'},
    {value: 'original_copy', label: 'Original copy', description: 'Snapshot the original once, on first edit.'},
    {value: 'full_versioning', label: 'Full versioning', description: 'Snapshot before every visual edit.'},
]

const KEYS = ['versioning_mode', 'trash_retention_days'] as const

export function StorageTab() {
    return (
        <>
            <UsageSection/>
            <RetentionSection/>
        </>
    )
}

function RetentionSection() {
    const {draft, set, bar} = useSettingsDraft(KEYS, (d) =>
        d.trash_retention_days < 1 || d.trash_retention_days > 3650 ? 'Retention must be between 1 and 3650 days' : null)
    return (
        <SettingsSection icon={History} title="Versions & trash">
            {!draft ? <Skeleton className="h-32 w-full"/> : <>
                <div className="space-y-3">
                    <Label>Versioning mode</Label>
                    <OptionRadio idPrefix="versioning" options={VERSIONING_OPTIONS} value={draft.versioning_mode}
                                 onChange={(v) => set({versioning_mode: v})}/>
                </div>
                <div className="space-y-1.5">
                    <Label htmlFor="trash-retention">Trash retention</Label>
                    <div className="flex items-center gap-2">
                        <NumberInput id="trash-retention" className="h-10 w-28" min={1} max={3650} step={1}
                                     value={draft.trash_retention_days}
                                     onChange={(e) => set({trash_retention_days: Math.round(Number(e.target.value) || 0)})}/>
                        <span className="text-sm text-muted-foreground">days</span>
                    </div>
                    <p className="text-xs text-muted-foreground">
                        How long your trashed photos are kept before being permanently deleted (1–3650).
                    </p>
                </div>
                <SaveBar {...bar}/>
            </>}
        </SettingsSection>
    )
}

// ---------- Usage (feature 22) ----------

function formatUsage(bytes: number): string {
    return bytes === 0 ? '0 KB' : formatBytes(bytes)
}

function BreakdownRow({label, bytes, swatchClassName}: { label: string; bytes: number; swatchClassName: string }) {
    return (
        <div className="flex items-center justify-between text-sm">
            <span className="flex items-center gap-2 text-muted-foreground">
                <span className={cn('h-2.5 w-2.5 shrink-0 rounded-sm', swatchClassName)}/>
                {label}
            </span>
            <span className="tabular-nums">{formatUsage(bytes)}</span>
        </div>
    )
}

function UsageSection() {
    const navigate = useNavigate()
    const {data: storage} = useStorage()
    if (!storage) {
        return <SettingsSection icon={HardDrive} title="Usage"><Skeleton className="h-24 w-full"/></SettingsSection>
    }

    const {quota_bytes, used_bytes, breakdown, reclaimable_trash_bytes, usage_ratio, warn_level} = storage
    const pct = quota_bytes && quota_bytes > 0 ? Math.min(100, Math.round((usage_ratio ?? 0) * 100)) : 0

    return (
        <SettingsSection icon={HardDrive} title="Usage" className="space-y-5">
            <div className="space-y-1.5">
                <div className="flex items-center justify-between text-sm">
                    <span>
                        <span className="font-medium tabular-nums">{formatUsage(used_bytes)}</span>
                        {quota_bytes && quota_bytes > 0 ? (
                            <span className="text-muted-foreground"> of {formatBytes(quota_bytes)} used</span>
                        ) : (
                            <span className="text-muted-foreground"> used · unlimited</span>
                        )}
                    </span>
                    {quota_bytes && quota_bytes > 0 && <span className="tabular-nums text-muted-foreground">{pct}%</span>}
                </div>
                <StorageBar breakdown={breakdown} quotaBytes={quota_bytes} usedBytes={used_bytes} className="rounded-full"/>
                {warn_level === 'full' && (
                    <p className="text-xs text-destructive">Storage is full. free up space (or empty your trash) before uploading more.</p>
                )}
                {warn_level === 'critical' && (
                    <p className="text-xs text-amber-600 dark:text-amber-500">You are almost out of space.</p>
                )}
            </div>

            <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2 sm:gap-x-8">
                <BreakdownRow label="Originals" bytes={breakdown.originals_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.originals}/>
                <BreakdownRow label="Versions" bytes={breakdown.versions_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.versions}/>
                <BreakdownRow label="Trashed originals" bytes={breakdown.originals_trashed_bytes}
                              swatchClassName={STORAGE_SEGMENT_CLASS.trashed}/>
                <BreakdownRow label="Trashed versions" bytes={breakdown.versions_trashed_bytes} swatchClassName={STORAGE_SEGMENT_CLASS.trashed}/>
            </div>

            {reclaimable_trash_bytes > 0 && (
                <div className="flex items-center justify-between gap-3 rounded-md border border-border bg-muted/30 px-3 py-2">
                    <span className="text-sm text-muted-foreground">
                        Empty your trash to reclaim{' '}
                        <span className="font-medium text-foreground">{formatBytes(reclaimable_trash_bytes)}</span>
                    </span>
                    <Button variant="outline" size="sm" className="h-7 shrink-0 gap-1.5" onClick={() => navigate('/?trash=only')}>
                        <Trash2 className="h-3.5 w-3.5"/>Open trash
                    </Button>
                </div>
            )}
        </SettingsSection>
    )
}
