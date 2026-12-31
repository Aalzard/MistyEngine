-- Hidden mouse: while playing, the cursor is hidden and locked at the centre of the game.
-- Copy this file to Assets/Editor/ in your project. Nothing else is needed.
--
-- Esc shows the cursor. A click inside the Scene Viewer hides it again. Stop always gives it
-- back. Scripts still read the mouse movement with Input.GetAxis("Mouse X").

Editor.On("PlayEntered", function()
    EditorCursor.Hide()
    EditorCursor.Lock()
end)
