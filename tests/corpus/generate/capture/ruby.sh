# Rails in development and production, and Ruby's stdlib WEBrick
run ruby alpine tail -f /dev/null
in_ ruby sh -s <<'S'
set -e
apk add -q --no-cache ruby ruby-dev build-base yaml-dev linux-headers tzdata git
gem install -q --no-document rails webrick rackup puma
cd /srv && rails new shop --api --minimal --skip-git --skip-active-record -q
cd shop && cp /gen/apps/rails/shop_controller.rb app/controllers/
cat > config/routes.rb <<'R'
Rails.application.routes.draw { get "/healthz", to: proc { [200, {}, ["ok"]] }; root to: "shop#all", via: :all; match "*path", to: "shop#all", via: :all }
R
sed -i 's/config.force_ssl = true/config.force_ssl = false/; s/config.assume_ssl = true//' config/environments/production.rb
sed -i '/^end/i config.hosts.clear' config/environments/development.rb
S
docker exec -e RAILS_ENV=development "$L-ruby" sh -c 'cd /srv/shop && exec bin/rails server -b 0.0.0.0 -p 80 > /logs/puma.log 2>&1' &
docker exec -e RAILS_ENV=production -e SECRET_KEY_BASE=corpus "$L-ruby" sh -c 'cd /srv/shop && exec bin/rails server -b 0.0.0.0 -p 81 -P /tmp/prod.pid > /logs/rails.production.log 2>&1' &
docker exec "$L-ruby" sh -c 'mkdir -p /srv/www/item && echo ok > /srv/www/index.html; echo ok > /srv/www/healthz && exec ruby -run -e httpd /srv/www -p 82 -b 0.0.0.0 > /logs/webrick.log 2>&1' &
replay ruby:80 ruby:81 ruby:82
in_ ruby cp /srv/shop/log/development.log /logs/rails.development.log
ver ruby in_ ruby ruby -v; ver rails in_ ruby rails -v; finish ruby; wait || true
