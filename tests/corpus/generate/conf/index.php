<?php
$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
if (preg_match('~^/status/(\d+)$~', $path, $m)) { http_response_code((int) $m[1]); if ($m[1] == 301) header('Location: /'); if ($m[1] == 500) error_log('PHP Warning:  demo failure'); }
if ($path === '/slow') usleep(1000 * (int) $_GET['ms']);
echo str_repeat('x', strlen($path) * 10);
