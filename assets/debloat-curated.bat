@echo off
setlocal
echo Removing common Windows bloat apps...
for %%A in (
  "Microsoft.BingNews"
  "Microsoft.BingWeather"
  "Microsoft.GetHelp"
  "Microsoft.Getstarted"
  "Microsoft.MicrosoftOfficeHub"
  "Microsoft.MicrosoftSolitaireCollection"
  "Microsoft.People"
  "Microsoft.SkypeApp"
  "Microsoft.WindowsFeedbackHub"
  "Microsoft.WindowsMaps"
  "Microsoft.WindowsSoundRecorder"
  "Microsoft.YourPhone"
  "Microsoft.ZuneMusic"
  "Microsoft.ZuneVideo"
  "MicrosoftTeams"
) do (
  powershell -NoProfile -Command "Get-AppxPackage -AllUsers %%~A | Remove-AppxPackage -AllUsers -ErrorAction SilentlyContinue" >nul 2>&1
)
echo Disabling Bing web search and suggestions...
reg add "HKCU\Software\Policies\Microsoft\Windows\Explorer" /v DisableSearchBoxSuggestions /t REG_DWORD /d 1 /f >nul 2>&1
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent" /v DisableWindowsConsumerFeatures /t REG_DWORD /d 1 /f >nul 2>&1
echo Disabling widgets button...
reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced" /v TaskbarDa /t REG_DWORD /d 0 /f >nul 2>&1
echo Debloat done.
exit /b 0
