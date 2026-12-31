using Microsoft.AspNetCore.HttpLogging;
using Serilog;
using Serilog.Formatting.Compact;
using MsLogger = Microsoft.Extensions.Logging.ILogger;

void Pay(int n) => throw new InvalidOperationException($"payment {n} declined");
void Events(MsLogger log)
{
    for (var n = 1; n <= 50; n++)
    {
        if (n % 10 == 0) { try { Pay(n); } catch (Exception e) { log.LogError(e, "charge failed for order {Order}", n); } }
        else if (n % 10 == 5) log.LogWarning("stock is low: {Left} left", n);
        else if (n % 10 == 7) log.LogDebug("cache miss key=order:{Order}", n);
        else if (n == 33) log.LogInformation("first line\nsecond line");
        else log.LogInformation("order {Order} created for {Customer}", n, $"café №{n}");
    }
}
var mode = args[0];
if (mode == "serilog")
{
    var l = new LoggerConfiguration().MinimumLevel.Debug().WriteTo.File("/logs/serilog.log").WriteTo.File(new CompactJsonFormatter(), "/logs/serilog.json.log").CreateLogger();
    using var f = new Serilog.Extensions.Logging.SerilogLoggerFactory(l, true);
    Events(f.CreateLogger("Shop.Orders"));
}
else if (mode == "web")
{
    var b = WebApplication.CreateBuilder(args);
    b.Services.AddW3CLogging(o => { o.LoggingFields = W3CLoggingFields.All; o.LogDirectory = "/logs"; o.FileName = "aspnet-w3c-"; o.FlushInterval = TimeSpan.FromSeconds(1); });
    b.Logging.ClearProviders();
    b.Host.UseSerilog((_, c) => c.WriteTo.File("/logs/serilog.requests.log").WriteTo.File(new CompactJsonFormatter(), "/logs/serilog.requests.json.log"));
    var app = b.Build();
    app.UseW3CLogging(); app.UseSerilogRequestLogging();
    app.Run(async c => { var p = c.Request.Path.Value!; if (p == "/slow") await Task.Delay(1100); if (p.StartsWith("/status/")) c.Response.StatusCode = int.Parse(p[8..]); if (c.Response.StatusCode != 301) await c.Response.WriteAsync("ok"); });
    app.Run("http://0.0.0.0:80");
}
else
{
    using var f = LoggerFactory.Create(b => { b.SetMinimumLevel(LogLevel.Debug); _ = mode switch { "json" => b.AddJsonConsole(), "systemd" => b.AddSystemdConsole(), "simple" => b.AddSimpleConsole(o => { o.SingleLine = true; o.TimestampFormat = "yyyy-MM-dd HH:mm:ss "; }), _ => b.AddConsole() }; });
    Events(f.CreateLogger("Shop.Orders"));
}
