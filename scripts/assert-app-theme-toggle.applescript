-- Accessibility smoke used by scripts/test-launch.sh --controls.
-- zudo-doc's ThemeToggle is a popup button labelled "Appearance: <mode>" that
-- opens a modal "Appearance" dialog with Light/Dark/System scheme radios.
-- The smoke opens it, picks a different mode, closes the dialog, requires the
-- trigger label to change, then restores the observed mode.  It is an interaction assertion,
-- not a network or livereload wait: the caller invokes it only after /docs/
-- is ready.

on run argv
  if (count of argv) is not 1 then error "Expected the probe-owned app PID"
  set targetPID to (item 1 of argv) as integer
  tell application "System Events"
    if not (exists (first application process whose unix id is targetPID)) then error "Probe-owned CCResDoc is not running"
    tell (first application process whose unix id is targetPID)
      set frontmost to true
      if (count of windows) = 0 then error "CCResDoc has no window"
      -- The sidecar's /docs/ can become ready just before the host navigation
      -- has published the WebKit AX tree. Wait for that host-owned boundary,
      -- never for a livereload event.
      set toggleSlot to missing value
      repeat with attempt from 1 to 150
        try
          set toggleSlot to my find_toggle_slot(front window)
        end try
        if toggleSlot is not missing value then exit repeat
        delay 0.1
      end repeat
      if toggleSlot is missing value then error "appearance ThemeToggle was not exposed by WebKit"
      -- The server-rendered trigger already carries its label but stays
      -- aria-disabled (AX enabled = false) until the island hydrates and
      -- syncs the stored preference. Read the mode only after that.
      set hydrated to false
      repeat with attempt from 1 to 150
        try
          if enabled of (my trigger_of(toggleSlot)) then
            set hydrated to true
            exit repeat
          end if
        end try
        delay 0.1
      end repeat
      if not hydrated then error "appearance ThemeToggle never left its pending (disabled) state"

      set beforeLabel to my trigger_label(toggleSlot)
      set beforeMode to my mode_of(beforeLabel)
      if beforeMode is "Dark" then
        set otherMode to "Light"
      else
        set otherMode to "Dark"
      end if

      set toggleSlot to my choose_mode(front window, toggleSlot, otherMode)
      set afterLabel to my wait_for_label(toggleSlot, "Appearance: " & otherMode)
      if afterLabel is not ("Appearance: " & otherMode) then error "ThemeToggle did not change from " & beforeLabel & " to " & otherMode & " (saw " & afterLabel & ")"

      -- Put the control back in the state this smoke observed on entry so the
      -- interaction assertion does not leave the selected mode flipped.
      set toggleSlot to my choose_mode(front window, toggleSlot, beforeMode)
      set restoredLabel to my wait_for_label(toggleSlot, beforeLabel)
      if restoredLabel is not beforeLabel then error "ThemeToggle did not restore " & beforeLabel & " (saw " & restoredLabel & ")"
      return "ThemeToggle interactive: " & beforeLabel & " -> " & afterLabel & " -> " & restoredLabel & " (restored)"
    end tell
  end tell
end run

-- The web area sits under Tauri's two groups and one scroll area. Its direct
-- children are page regions (browser chrome, site header, sidebar, ...). The
-- toggle's slot is one level below a region; the generated sidebar tree is
-- never traversed.
on find_toggle_slot(windowElement)
  tell application "System Events"
    set webArea to my find_web_area(windowElement)
    if webArea is missing value then return missing value
    repeat with region in (UI elements of webArea)
      set region to contents of region
      if (my attr(region, "description")) is not "Documentation sidebar" then
        try
          repeat with slot in (UI elements of region)
            set slot to contents of slot
            if my is_trigger(slot) then return region
            try
              repeat with child in (UI elements of slot)
                if my is_trigger(contents of child) then return slot
              end repeat
            end try
          end repeat
        end try
      end if
    end repeat
  end tell
  return missing value
end find_toggle_slot

on find_web_area(windowElement)
  tell application "System Events"
    set candidate to windowElement
    repeat 5 times
      try
        set candidate to UI element 1 of candidate
      on error
        return missing value
      end try
      if (my attr(candidate, "role")) is "AXWebArea" then return candidate
    end repeat
  end tell
  return missing value
end find_web_area

on is_trigger(candidate)
  if (my attr(candidate, "role")) is not "AXPopUpButton" then return false
  return (my attr(candidate, "description")) starts with "Appearance: "
end is_trigger

on trigger_of(toggleSlot)
  tell application "System Events"
    repeat with child in (UI elements of toggleSlot)
      if my is_trigger(contents of child) then return contents of child
    end repeat
  end tell
  error "appearance trigger disappeared"
end trigger_of

on trigger_label(toggleSlot)
  return my attr(my trigger_of(toggleSlot), "description")
end trigger_label

on mode_of(label)
  if label does not start with "Appearance: " then error "unexpected appearance label " & label
  return text 13 thru -1 of label
end mode_of

-- An open modal dialog makes the rest of the page inert, so WebKit exposes
-- only the dialog under the web area and the trigger's slot goes away until
-- it closes. Choosing a scheme leaves the dialog open; this closes it and
-- returns the slot once the page is exposed again.
on choose_mode(windowElement, toggleSlot, modeName)
  tell application "System Events"
    click (my trigger_of(toggleSlot))
    set dialogElement to missing value
    set chosen to false
    repeat with attempt from 1 to 50
      try
        set dialogElement to my find_dialog(windowElement)
        if dialogElement is not missing value then
          set choice to my find_child(my find_child(dialogElement, "AXRadioGroup", "Color scheme"), "AXRadioButton", modeName)
          if choice is not missing value then
            click choice
            set chosen to true
            exit repeat
          end if
        end if
      end try
      delay 0.1
    end repeat
    if not chosen then error "Appearance dialog did not expose a " & modeName & " radio"
    set closeButton to my find_child(dialogElement, "AXButton", "Close")
    if closeButton is missing value then error "Appearance dialog did not expose its Close button"
    click closeButton
  end tell
  repeat with attempt from 1 to 50
    set reopened to missing value
    try
      set reopened to my find_toggle_slot(windowElement)
    end try
    if reopened is not missing value then return reopened
    delay 0.1
  end repeat
  error "Appearance dialog did not close after choosing " & modeName
end choose_mode

on find_dialog(windowElement)
  set webArea to my find_web_area(windowElement)
  if webArea is missing value then return missing value
  return my find_child(webArea, "AXGroup", "Appearance")
end find_dialog

on find_child(parentElement, roleName, titleText)
  if parentElement is missing value then return missing value
  tell application "System Events"
    repeat with child in (UI elements of parentElement)
      set child to contents of child
      if (my attr(child, "role")) is roleName and (my attr(child, "title")) is titleText then return child
    end repeat
  end tell
  return missing value
end find_child

on wait_for_label(toggleSlot, expected)
  set seen to ""
  repeat with attempt from 1 to 50
    try
      set seen to my trigger_label(toggleSlot)
    end try
    if seen is expected then return seen
    delay 0.1
  end repeat
  return seen
end wait_for_label

on attr(candidate, attributeName)
  tell application "System Events"
    try
      if attributeName is "role" then return (role of candidate as text)
      if attributeName is "description" then return (description of candidate as text)
      if attributeName is "title" then return (title of candidate as text)
    on error
      return ""
    end try
  end tell
  return ""
end attr
