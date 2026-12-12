# The verification sweep (tools/sweep.mjs): tools\sweep.ps1 fast|full [options]
& node (Join-Path $PSScriptRoot 'sweep.mjs') @args
exit $LASTEXITCODE
