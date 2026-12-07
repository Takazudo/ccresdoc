-- Packaged lifecycle helper used by scripts/test-macos-lifecycle.sh.
-- Opens Settings with Command-, on the probe-owned host, replaces the
-- Preferred port with argv 2 and presses Save, which applies the server
-- change and restarts documentation. It returns as soon as Save was pressed;
-- the caller observes the restart through the host log and process table.

on run argv
  if (count of argv) is not 2 then error "Expected the probe-owned app PID and a port"
  set targetPID to (item 1 of argv) as integer
  set newPort to item 2 of argv
  tell application "System Events"
    if not (exists (first application process whose unix id is targetPID)) then error "Probe-owned CCResDoc is not running"
    tell (first application process whose unix id is targetPID)
      set frontmost to true
      repeat with attempt from 1 to 50
        if frontmost then exit repeat
        delay 0.1
      end repeat
      if not (exists window "CCResDoc Settings") then keystroke "," using command down
      set settingsWindow to missing value
      repeat with attempt from 1 to 100
        if exists window "CCResDoc Settings" then
          set settingsWindow to window "CCResDoc Settings"
          exit repeat
        end if
        delay 0.1
      end repeat
      if settingsWindow is missing value then error "Command-, did not open CCResDoc Settings"

      set portField to missing value
      set saveButton to missing value
      set idleDeadline to (current date) + 30
      repeat
        set portField to my find_port_field(settingsWindow)
        set saveButton to my find_button(settingsWindow, "Save")
        if portField is not missing value and saveButton is not missing value then
          if my cancel_enabled(settingsWindow) then exit repeat
        end if
        if (current date) > idleDeadline then error "Settings never exposed an idle Preferred port form"
        delay 0.1
      end repeat

      set focused of portField to true
      delay 0.1
      keystroke "a" using command down
      keystroke newPort
      set saveDeadline to (current date) + 10
      repeat
        set fieldValue to ""
        try
          set fieldValue to (value of portField as text)
        end try
        if fieldValue is newPort and (enabled of saveButton) then exit repeat
        if (current date) > saveDeadline then error "Preferred port never read " & newPort & " with Save enabled (saw " & fieldValue & ")"
        delay 0.1
      end repeat
      -- submit() drops a press that lands while a per-keystroke validation
      -- is still running. An accepted press makes the form busy, which
      -- disables Cancel for the apply; press again until that is observed.
      repeat with pressAttempt from 1 to 5
        if enabled of saveButton then perform action "AXPress" of saveButton
        repeat with attempt from 1 to 30
          if not (my cancel_enabled(settingsWindow)) then return "Settings Save accepted with preferred port " & newPort & " (press " & pressAttempt & ")"
          delay 0.1
        end repeat
      end repeat
      error "Settings never started applying preferred port " & newPort
    end tell
  end tell
end run

-- Keep variable names clear of System Events terms and decide outside try
-- blocks (see assert-app-menu-hide.applescript).
on find_port_field(settingsWindow)
  tell application "System Events"
    set allItems to entire contents of settingsWindow
    repeat with candidateRef in allItems
      set candidateItem to contents of candidateRef
      set candidateRole to ""
      set candidateText to ""
      try
        set candidateRole to (role of candidateItem as text)
      end try
      if candidateRole is "AXTextField" or candidateRole is "AXIncrementor" then
        try
          set candidateText to (description of candidateItem as text)
        end try
        if candidateText is "" then
          try
            set candidateText to (title of candidateItem as text)
          end try
        end if
        if candidateText starts with "Preferred port" then return candidateItem
      end if
    end repeat
  end tell
  return missing value
end find_port_field

on find_button(settingsWindow, buttonName)
  tell application "System Events"
    set allItems to entire contents of settingsWindow
    repeat with candidateRef in allItems
      set candidateItem to contents of candidateRef
      set buttonTitle to ""
      try
        if (role of candidateItem as text) is "AXButton" then set buttonTitle to (title of candidateItem as text)
      end try
      if buttonTitle is buttonName then return candidateItem
    end repeat
  end tell
  return missing value
end find_button

on cancel_enabled(settingsWindow)
  set cancelButton to my find_button(settingsWindow, "Cancel")
  if cancelButton is missing value then return false
  tell application "System Events" to return (enabled of cancelButton)
end cancel_enabled
