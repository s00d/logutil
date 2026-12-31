<?php
namespace App\Controller;
use Psr\Log\LoggerInterface;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Attribute\Route;
class ShopController {
    #[Route('/order/{n}', requirements: ['n' => '\d+'])]
    public function order(int $n, LoggerInterface $log): Response {
        if ($n % 10 === 0) throw new \RuntimeException("payment $n declined");
        $log->info('order {n} created', ['n' => $n, 'customer' => "café №$n", 'duration_ms' => $n * 3]);
        return new Response('ok');
    }
}
