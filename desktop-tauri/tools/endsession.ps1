# Send the shell's session-end window what Windows sends at log off / shut
# down (WM_QUERYENDSESSION, then WM_ENDSESSION with wParam = TRUE). Only a
# window message to the test's own process; no input. Usage: endsession.ps1 -Id <pid>
param([int]$Id)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class GlU32 {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, UIntPtr w, IntPtr l, uint f, uint t, out UIntPtr r);
}
"@
$h = [GlU32]::FindWindowW("Gleanash.Beta.SessionEnd", "gl-session-$Id")
if ($h -eq [IntPtr]::Zero) { Write-Output '{"found":false}'; exit 1 }
$r = [UIntPtr]::Zero
$t0 = Get-Date
[void][GlU32]::SendMessageTimeoutW($h, 0x11, [UIntPtr]::Zero, [IntPtr]::Zero, 0, 20000, [ref]$r)
$q = $r.ToUInt64()
[void][GlU32]::SendMessageTimeoutW($h, 0x16, [UIntPtr]::new(1), [IntPtr]::Zero, 0, 20000, [ref]$r)
$ms = ((Get-Date) - $t0).TotalMilliseconds
Write-Output ("{""found"":true,""query"":$q,""ms"":" + [math]::Round($ms) + "}")
