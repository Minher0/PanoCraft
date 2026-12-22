; An update writes over the former version: what it no longer has is removed here.
!macro NSIS_HOOK_POSTINSTALL
  ; the AI filling, until 0.4
  Delete "$INSTDIR\onnxruntime.dll"
  Delete "$INSTDIR\DirectML.dll"
  Delete "$INSTDIR\LICENSES\lama.txt"
!macroend
