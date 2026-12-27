import type {MouseEvent} from 'react'
import {type LinkProps, useNavigate} from 'react-router-dom'
import {useUnsavedChanges} from '@/stores/unsavedChanges'

/** A click that stays in this tab; any other one (⌘/Ctrl, Shift, middle…) is the browser's. */
export const isPlainClick = (e: MouseEvent) => e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey

/** `navigate` through the unsaved-changes guard of the open editor. */
export function useAppNavigate() {
    const navigate = useNavigate()
    return (to: LinkProps['to'], opts?: Pick<LinkProps, 'replace' | 'state'>) =>
        useUnsavedChanges.getState().guard(() => navigate(to, opts))
}
