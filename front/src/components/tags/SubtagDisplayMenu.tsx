// How a tag shows its children (34 §3): tile shape, sidebar thumbnails, collapsed by default. Shared
// by the tag tree's row and root menus and the gallery's View menu.

import {LayoutGrid} from 'lucide-react'
import {
    DropdownMenuCheckboxItem,
    DropdownMenuLabel,
    DropdownMenuRadioGroup,
    DropdownMenuRadioItem,
    DropdownMenuSeparator,
    DropdownMenuSub,
    DropdownMenuSubContent,
    DropdownMenuSubTrigger,
} from '@/components/ui/dropdown-menu'
import {useWriteTagMeta} from '@/hooks/useTags'
import type {TagMeta, TagTileShape} from '@/lib/types'

const SHAPES: { value: TagTileShape; label: string }[] = [
    {value: 'landscape', label: 'Landscape'},
    {value: 'portrait', label: 'Portrait'},
    {value: 'round', label: 'Round'},
]

export function SubtagDisplayChoices({path, meta}: { path: string; meta: TagMeta | null | undefined }) {
    const write = useWriteTagMeta()
    return (
        <>
            <DropdownMenuLabel className="text-xs text-muted-foreground">Subtag tiles</DropdownMenuLabel>
            <DropdownMenuRadioGroup value={meta?.children_shape ?? 'landscape'}
                                    onValueChange={(v) => write({tag_path: path, children_shape: v as TagTileShape})}>
                {SHAPES.map((s) => (
                    <DropdownMenuRadioItem key={s.value} value={s.value}>{s.label}</DropdownMenuRadioItem>
                ))}
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator/>
            <DropdownMenuCheckboxItem checked={meta?.children_collapsed ?? false}
                                      onCheckedChange={(v) => write({tag_path: path, children_collapsed: v})}>
                Collapsed by default
            </DropdownMenuCheckboxItem>
            <DropdownMenuCheckboxItem checked={meta?.children_thumbnails ?? false}
                                      onCheckedChange={(v) => write({tag_path: path, children_thumbnails: v})}>
                Thumbnails in sidebar
            </DropdownMenuCheckboxItem>
        </>
    )
}

export function SubtagDisplaySubmenu(props: { path: string; meta: TagMeta | null | undefined }) {
    return (
        <DropdownMenuSub>
            <DropdownMenuSubTrigger>
                <LayoutGrid className="mr-2 h-3.5 w-3.5"/>
                Subtag display
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent className="w-52">
                <SubtagDisplayChoices {...props}/>
            </DropdownMenuSubContent>
        </DropdownMenuSub>
    )
}
