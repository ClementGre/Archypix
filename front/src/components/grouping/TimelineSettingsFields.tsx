// A timeline model's settings (feature 40 §7.3): thresholds, name templates, series-tag removal, and
// the board's place corrections — removing an entry undoes that correction.

import {X} from 'lucide-react'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {SettingInfo, SettingLabel} from './SettingLabel'
import {NumberInput} from '@/components/ui/number-input'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {groupAt, groupName} from '@/lib/models'
import type {ModelGroup, TimelineSettings} from '@/lib/types'

type NumKey = 'zone_radius_m' | 'zone_min_days' | 'zone_min_months' | 'max_gap_hours' | 'min_pictures' | 'series_radius_m'
type ListKey = 'zones' | 'not_zones' | 'no_series'
type NameKey = 'event' | 'series' | 'zone'

/** Server defaults (`TimelineSettings::default`), shown as placeholders. */
const NUMS: [NumKey, string, string, number][] = [
    ['zone_radius_m', 'Zone radius', 'm', 1000],
    ['zone_min_days', 'Zone: distinct days', 'days', 10],
    ['zone_min_months', 'Zone: across', 'months', 3],
    ['max_gap_hours', 'Event: longest gap', 'hours', 36],
    ['min_pictures', 'Event: at least', 'pictures', 10],
    ['series_radius_m', 'Series radius', 'm', 20000],
]
const NAMES: [NameKey, string, string][] = [
    ['event', 'Event', '{place}_{year}_{month}'],
    ['series', 'Series', '{place}'],
    ['zone', 'Zone', '{place}'],
]
const LISTS: [ListKey, string][] = [
    ['zones', 'Places made zones'],
    ['not_zones', 'Places that are not zones'],
    ['no_series', 'Places split out of series'],
]

export function TimelineSettingsFields({settings, groups, onChange}: {
    settings: TimelineSettings
    groups: ModelGroup[]
    onChange: (s: TimelineSettings) => void
}) {
    const names = settings.names ?? {}
    const setName = (k: NameKey, v: string) => {
        const next = {...names, [k]: v.trim() ? v : undefined}
        onChange({...settings, names: Object.values(next).some(Boolean) ? next : undefined})
    }
    const corrections = LISTS.filter(([k]) => settings[k]?.length)

    return (
        <div className="space-y-3 rounded-lg border p-3 text-sm">
            <div className="grid grid-cols-2 gap-2">
                {NUMS.map(([k, label, unit, def]) => (
                    <div key={k} className="space-y-1">
                        <SettingLabel help={k}>{label}</SettingLabel>
                        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
                            <NumberInput min={1} value={settings[k] ?? ''} placeholder={String(def)} className="h-7 text-xs"
                                         onChange={(e) => onChange({...settings, [k]: e.target.value === '' ? undefined : Number(e.target.value)})}/>
                            {unit}
                        </div>
                    </div>
                ))}
            </div>
            <label className="flex items-start gap-2">
                <Checkbox checked={settings.events_in_zones ?? false} className="mt-0.5"
                          onCheckedChange={(v) => onChange({...settings, events_in_zones: v === true || undefined})}/>
                <span>
                    Events inside zones <SettingInfo help="events_in_zones"/>
                    <span className="block text-xs text-muted-foreground">Also finds dense bursts at home, e.g. a birthday.</span>
                </span>
            </label>
            <div className="space-y-1.5">
                <SettingLabel help="names">Names</SettingLabel>
                {NAMES.map(([k, label, def]) => (
                    <div key={k} className="flex items-center gap-2">
                        <span className="w-12 text-xs text-muted-foreground">{label}</span>
                        <Input value={names[k] ?? ''} placeholder={def} className="h-7 flex-1 font-mono text-xs"
                               onChange={(e) => setName(k, e.target.value)}/>
                    </div>
                ))}
                <p className="text-[11px] text-muted-foreground">
                    <code>{'{place} {country} {region}'}</code> and the date placeholders of segmentation services. New groups only.
                </p>
            </div>
            <div className="space-y-1">
                <SettingLabel help="series_removal">Removing a series tag from a picture</SettingLabel>
                <Select value={settings.series_removal ?? 'picture'}
                        onValueChange={(v) => onChange({...settings, series_removal: v as TimelineSettings['series_removal']})}>
                    <SelectTrigger className="h-8 text-xs"><SelectValue/></SelectTrigger>
                    <SelectContent>
                        <SelectItem value="picture">Takes that picture out of the series</SelectItem>
                        <SelectItem value="event">Takes its event out of the series</SelectItem>
                        <SelectItem value="series">Splits the whole series</SelectItem>
                    </SelectContent>
                </Select>
            </div>
            <div className="space-y-1">
                <SettingLabel help="place_corrections">Place corrections</SettingLabel>
                {corrections.length === 0 && (
                    <p className="text-[11px] text-muted-foreground">None. Make them from a group's menu on the board.</p>
                )}
                {corrections.map(([k, label]) => (
                    <div key={k} className="space-y-0.5">
                        <span className="text-[11px] text-muted-foreground">{label}</span>
                        <div className="flex flex-wrap gap-1">
                            {settings[k]!.map((point, i) => {
                                const g = groupAt(groups, point)
                                return (
                                    <span key={i} className="flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-xs">
                                        {g?.data.place?.label ?? (g ? groupName(g) : `${point[0].toFixed(3)}, ${point[1].toFixed(3)}`)}
                                        <button aria-label="Undo this correction" className="text-muted-foreground hover:text-foreground"
                                                onClick={() => onChange({...settings, [k]: settings[k]!.filter((_, j) => j !== i)})}>
                                            <X className="h-3 w-3"/>
                                        </button>
                                    </span>
                                )
                            })}
                        </div>
                    </div>
                ))}
            </div>
        </div>
    )
}
