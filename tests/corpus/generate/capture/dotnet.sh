run dotnet -e DOTNET_CLI_TELEMETRY_OPTOUT=1 -e DOTNET_NOLOGO=1 -e DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 alpine tail -f /dev/null
in_ dotnet sh -s <<'S'
set -e
apk add -q --no-cache dotnet10-sdk
cp -r /gen/apps/dotnet /srv/app && cd /srv/app && dotnet publish -c Release -o /srv/out
cd /srv/out
for m in default json simple systemd; do dotnet shop.dll $m > /logs/dotnet.$m.log; done
dotnet shop.dll serilog
S
docker exec "$L-dotnet" sh -c 'cd /srv/out && exec dotnet shop.dll web' & web=$!
replay dotnet:80
in_ dotnet pkill -INT -f 'shop.dll web'; wait $web || true
cat "$OUT"/aspnet-w3c-*.txt > "$OUT/aspnet-w3c.log"; rm "$OUT"/aspnet-w3c-*.txt
ver dotnet in_ dotnet dotnet --version; printf 'serilog.aspnetcore	9.0.0\n' >> "$OUT/versions.tsv"
