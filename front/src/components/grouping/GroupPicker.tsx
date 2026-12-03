// A searchable list of a model's groups (feature 40 §16), shaped like `TagPicker`'s list: the name
// first, its tag path under it, matched on both. Inline in the face menu and the board's merge,
// behind a button (`GroupPickerButton`) in the tree and rule editors.

import {type ReactNode, useState} from 'react'
import {Check, ChevronDown, UserPlus} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList} from '@/components/ui/command'
import {groupName} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {ModelGroup} from '@/lib/types'

export function GroupPicker({groups, onPick, selected, heading, placeholder = 'Search…', empty = 'Nothing found.', onCreate, createLabel = 'New', badge, disabled, children}: {
    groups: ModelGroup[]
    onPick: (g: ModelGroup) => void
    /** Marked with a check. */
    selected?: string | string[]
    heading?: string
    placeholder?: string
    empty?: string
    /** Offered when the typed text names no group. */
    onCreate?: (name: string) => void
    createLabel?: string
    badge?: (g: ModelGroup) => ReactNode
    disabled?: (g: ModelGroup) => boolean
    /** More command groups after the list. */
    children?: ReactNode
}) {
    const [text, setText] = useState('')
    const typed = text.trim()
    const exists = !!typed && groups.some((g) => groupName(g).toLowerCase() === typed.toLowerCase())
    const checked = (id: string) => (Array.isArray(selected) ? selected.includes(id) : selected === id)
    return (
        <Command className="bg-transparent">
            <CommandInput value={text} onValueChange={setText} placeholder={placeholder}/>
            <CommandList className="max-h-64">
                <CommandEmpty>{typed && onCreate ? null : empty}</CommandEmpty>
                {onCreate && typed && !exists && (
                    <CommandGroup>
                        <CommandItem value={`__new ${typed}`} onSelect={() => onCreate(typed)}>
                            <UserPlus className="mr-2 h-4 w-4"/> {createLabel} “{typed}”
                        </CommandItem>
                    </CommandGroup>
                )}
                <CommandGroup heading={heading}>
                    {groups.map((g) => {
                        const path = g.path ? TagPath.toDisplay(g.path) : g.slug
                        return (
                            <CommandItem key={g.id} value={`${groupName(g)} ${path} ${g.id}`} onSelect={() => onPick(g)}
                                         disabled={disabled?.(g)}>
                                <Check className={cn('mr-2 h-3.5 w-3.5 shrink-0', checked(g.id) ? 'opacity-100' : 'opacity-0')}/>
                                <span className="flex min-w-0 flex-1 flex-col">
                                    <span className={cn('truncate', g.data.unnamed && 'italic')}>{groupName(g)}</span>
                                    {path !== groupName(g) && (
                                        <span className="truncate font-mono text-[10px] text-muted-foreground">{path}</span>
                                    )}
                                </span>
                                {badge?.(g)}
                            </CommandItem>
                        )
                    })}
                </CommandGroup>
                {children}
            </CommandList>
        </Command>
    )
}

/** The picker behind a select-like button. `multiple` keeps it open to toggle several groups. */
export function GroupPickerButton({label, placeholder, multiple, className, children, ...picker}: Omit<Parameters<typeof GroupPicker>[0], 'children'> & {
    label: ReactNode
    multiple?: boolean
    className?: string
    /** Extra command groups, handed the popover's `close`. */
    children?: (close: () => void) => ReactNode
}) {
    const [open, setOpen] = useState(false)
    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger asChild>
                <Button variant="outline" size="sm" className={cn('h-8 justify-between font-normal', className)}>
                    <span className="truncate">{label}</span>
                    <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60"/>
                </Button>
            </PopoverTrigger>
            <PopoverContent className="w-64 p-0" align="start">
                <GroupPicker {...picker} placeholder={placeholder} onPick={(g) => {
                    picker.onPick(g)
                    if (!multiple) setOpen(false)
                }}>
                    {children?.(() => setOpen(false))}
                </GroupPicker>
            </PopoverContent>
        </Popover>
    )
}
