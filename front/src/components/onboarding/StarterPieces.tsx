// The starter pack's pieces (feature 41 §2) as a list of rows, each with a control the caller picks.
import type {ReactNode} from 'react'
import type {StarterPieceState} from '@/lib/types'
import {PIECES} from './pieces'

export function StarterPieceList({states, control}: {
    states: StarterPieceState[]
    control: (state: StarterPieceState) => ReactNode
}) {
    return (
        <ul className="divide-y rounded-lg border">
            {states.map((s) => {
                const {label, about, icon: Icon} = PIECES[s.id]
                return (
                    <li key={s.id} className="flex items-center gap-3 px-3 py-2">
                        <Icon className="h-4 w-4 shrink-0 text-muted-foreground"/>
                        <div className="min-w-0 flex-1">
                            <p className="text-sm font-medium">{label}</p>
                            <p className="text-xs text-muted-foreground">{about}</p>
                        </div>
                        {control(s)}
                    </li>
                )
            })}
        </ul>
    )
}
