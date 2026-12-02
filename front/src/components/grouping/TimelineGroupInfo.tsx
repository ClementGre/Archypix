// A timeline group's facts on the model page (feature 40 §7.3): place, span, flags, and the GeoNames
// credit owed wherever its place names show (CC BY 4.0).

import {TIMELINE_KIND_LABEL} from '@/lib/models'
import {formatRange} from '@/lib/utils'
import type {ModelGroup} from '@/lib/types'

export function GeoNamesCredit() {
    return (
        <p className="px-1 text-[10px] text-muted-foreground">
            Place names from{' '}
            <a href="https://www.geonames.org/" target="_blank" rel="noreferrer" className="underline">GeoNames</a>,{' '}
            <a href="https://creativecommons.org/licenses/by/4.0/" target="_blank" rel="noreferrer" className="underline">CC BY 4.0</a>.
        </p>
    )
}

export function TimelineGroupInfo({group, parent}: { group: ModelGroup; parent: ModelGroup | null }) {
    const d = group.data
    const p = d.place
    const where = p ? [p.city, p.admin2, p.region, p.country].filter((x, i, a) => x && a.indexOf(x) === i).join(', ') : null
    return (
        <div className="space-y-1.5 rounded-lg border p-3 text-sm">
            <div className="flex flex-wrap gap-x-3 gap-y-1 text-xs text-muted-foreground">
                <span className="font-medium text-foreground">{d.kind ? TIMELINE_KIND_LABEL[d.kind] : 'Group'}</span>
                <span>{where ?? 'No place (no geotagged picture)'}</span>
                {d.kind !== 'zone' && <span>{formatRange(d.starts_at ?? null, d.ends_at ?? null)}</span>}
                <span>{d.days ?? 0} day{d.days === 1 ? '' : 's'}</span>
                {parent && <span>in series {parent.display_name?.trim() || parent.slug}</span>}
            </div>
            {d.manual && <p className="text-xs text-muted-foreground">Made from a new tag: exactly the pictures you tagged.</p>}
            {d.detached && <p className="text-xs text-muted-foreground">Taken out of series: it joins none.</p>}
            {d.conflict && (
                <p className="text-xs text-amber-600 dark:text-amber-500">
                    A new picture bridged this group and another one: both were kept. Merge them if they are one.
                </p>
            )}
            {p && <GeoNamesCredit/>}
        </div>
    )
}
