-- Full screen Scene Viewer: press F11 while playing.
-- Copy this file to Assets/Editor/ in your project. Nothing else is needed.
--
-- F11 makes the game fill the whole monitor, with no title bar, tabs or toolbars.
-- F11 again, or Stop, brings back the window and the panels exactly as they were.

local before = nil -- the layout from before F11

local function enter()
    before = EditorPanels.SaveLayout()
    EditorPanels.Maximize("Scene Viewer", { toolbar = false, tabs = false })
    EditorWindow.titleBar = false
    EditorWindow.menuBar = false
    EditorWindow.toolBar = false
    EditorWindow.statusBar = false
    EditorWindow.fullScreen = true
    GameView.focused = true
end

local function leave()
    EditorWindow.fullScreen = false
    EditorPanels.RestoreLayout(before)
    before = nil
end

Shortcut.Register("F11", function()
    if before then leave() else enter() end
end, "Playing")

-- Stop puts the window and the panels back by itself; this only forgets the saved layout.
Editor.On("PlayExited", function()
    before = nil
end)
