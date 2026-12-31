---
title: logutil
description: A terminal analyser for logs of any size. It detects the format by itself and reads gigabytes in seconds.
navigation: false
---

::code-group

```bash [macOS, Linux]
curl -fsSL https://raw.githubusercontent.com/s00d/logutil/main/install.sh | sh
```

```powershell [Windows]
irm https://raw.githubusercontent.com/s00d/logutil/main/install.ps1 | iex
```

::

```bash
logutil access.log --count -1
```
