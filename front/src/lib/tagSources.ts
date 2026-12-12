import type {TagSource} from '@/lib/types'

/** Short provenance label per tag source. */
export const SOURCE_LABEL: Record<TagSource, string> = {
    manual: 'you',
    rule: 'rule',
    segment: 'calendar',
    share_mapping: 'share filing',
    incoming_share: 'shared',
    grouping: 'smart group',
}

/** Per-source accent colour for the small provenance tags. */
export const SOURCE_COLOR: Record<TagSource, string> = {
    manual: 'bg-blue-500/15 text-blue-400',
    rule: 'bg-emerald-500/15 text-emerald-400',
    segment: 'bg-violet-500/15 text-violet-400',
    share_mapping: 'bg-amber-500/15 text-amber-400',
    incoming_share: 'bg-sky-500/15 text-sky-400',
    grouping: 'bg-pink-500/15 text-pink-400',
}
