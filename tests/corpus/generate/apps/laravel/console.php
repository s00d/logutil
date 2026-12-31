<?php // replaces routes/console.php of a fresh Laravel
use Illuminate\Support\Facades\{Artisan, Log};
Artisan::command('corpus', function () {
    foreach (['single', 'stderr'] as $channel) {
        $log = Log::channel($channel);
        for ($n = 1; $n <= 50; $n++) {
            $f = ['order' => $n, 'customer' => "café №$n", 'duration_ms' => $n * 3];
            if ($n % 10 === 0) { try { (function () use ($n) { throw new RuntimeException("payment $n declined"); })(); } catch (Throwable $e) { $log->error('charge failed', $f + ['exception' => $e]); } }
            elseif ($n % 10 === 5) $log->warning("stock is low: $n left");
            elseif ($n % 10 === 7) $log->debug("cache miss key=order:$n");
            elseif ($n === 33) $log->info("first line\nsecond line", $f);
            else $log->info("order $n created", $f);
        }
    }
});
