import * as React from "react"
import * as PopoverPrimitive from "@radix-ui/react-popover"

import {cn} from "@/lib/utils"
import {useIsMobile} from "@/hooks/useMediaQuery"

const Popover = PopoverPrimitive.Root

const PopoverTrigger = PopoverPrimitive.Trigger

const PopoverAnchor = PopoverPrimitive.Anchor

const PopoverContent = React.forwardRef<
    React.ElementRef<typeof PopoverPrimitive.Content>,
    React.ComponentPropsWithoutRef<typeof PopoverPrimitive.Content> & {
        /** Portal target, e.g. the fullscreen element (outside it nothing paints). */
        container?: HTMLElement | null
    }
>(({className, align = "center", side, sideOffset = 4, collisionPadding = 8, container, ...props}, ref) => {
    // A left/right side only flips, never shifts horizontally — on a phone neither side has room, so drop below.
    const mobile = useIsMobile()
    return (
    <PopoverPrimitive.Portal container={container}>
        <PopoverPrimitive.Content
            ref={ref}
            align={align}
            side={mobile && (side === "left" || side === "right") ? "bottom" : side}
            sideOffset={sideOffset}
            collisionPadding={collisionPadding}
            className={cn(
                "z-50 w-72 max-w-[calc(100vw-1rem)] max-h-[var(--radix-popover-content-available-height)] overflow-y-auto rounded-md border bg-popover p-4 text-popover-foreground shadow-md outline-none data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95 data-[state=open]:zoom-in-95 data-[side=bottom]:slide-in-from-top-2 data-[side=left]:slide-in-from-right-2 data-[side=right]:slide-in-from-left-2 data-[side=top]:slide-in-from-bottom-2 origin-[--radix-popover-content-transform-origin]",
                className
            )}
            {...props}
        />
    </PopoverPrimitive.Portal>
    )
})
PopoverContent.displayName = PopoverPrimitive.Content.displayName

export {Popover, PopoverTrigger, PopoverAnchor, PopoverContent}
