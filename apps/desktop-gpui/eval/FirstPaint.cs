using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;

// Finds the largest visible, uncloaked top-level window of a process set, and
// samples its screen pixels so the eval can tell when its content first matches
// the settled frame.
public static class FirstPaint {
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT r, int size);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int v, int size);
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }

  public static int[] FindWindow(int[] pids) {
    var set = new HashSet<uint>(); foreach (var p in pids) set.Add((uint)p);
    int[] best = null; long bestArea = 0;
    EnumWindows((h, l) => {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (!set.Contains(pid) || !IsWindowVisible(h)) return true;
      int cloaked; DwmGetWindowAttribute(h, 14, out cloaked, 4);
      if (cloaked != 0) return true;
      RECT r; if (DwmGetWindowAttribute(h, 9, out r, 16) != 0) return true;
      long area = (long)(r.R - r.L) * (r.B - r.T);
      if (area > bestArea && r.R - r.L > 50 && r.B - r.T > 50) { bestArea = area; best = new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
      return true;
    }, IntPtr.Zero);
    return best;
  }

  // 48x48 grid of RGB samples from the window's screen rectangle.
  public static int[] Sample(int[] rect) {
    using (var bmp = new Bitmap(rect[2], rect[3]))
    using (var g = Graphics.FromImage(bmp)) {
      g.CopyFromScreen(rect[0], rect[1], 0, 0, new Size(rect[2], rect[3]));
      var s = new int[48 * 48];
      for (int y = 0; y < 48; y++) for (int x = 0; x < 48; x++)
        s[y * 48 + x] = bmp.GetPixel(x * (rect[2] - 1) / 47, y * (rect[3] - 1) / 47).ToArgb() & 0xFFFFFF;
      return s;
    }
  }

  // Skips the outer ring of samples: the window border blends with whatever is
  // behind the window (a live app behind it kept that ring near 0.97 in round 18).
  public static double Match(int[] a, int[] b) {
    int same = 0, n = 0;
    for (int i = 0; i < a.Length; i++) {
      int x = i % 48, y = i / 48;
      if (x == 0 || y == 0 || x == 47 || y == 47) continue;
      n++;
      int d = Math.Abs(((a[i] >> 16) & 255) - ((b[i] >> 16) & 255)) + Math.Abs(((a[i] >> 8) & 255) - ((b[i] >> 8) & 255)) + Math.Abs((a[i] & 255) - (b[i] & 255));
      if (d < 24) same++;
    }
    return (double)same / n;
  }
}
