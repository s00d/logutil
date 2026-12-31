class ShopController < ActionController::API
  def all
    path = request.path
    raise "item 7 is cursed" if path == "/item/7"
    sleep 1.1 if path == "/slow"
    logger.warn "stock is low" if path == "/api/orders"
    render plain: "ok", status: (path[%r{\A/status/(\d+)\z}, 1] || 200).to_i
  end
end
