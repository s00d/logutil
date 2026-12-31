<%
String p = request.getRequestURI();
if (p.startsWith("/status/")) { int s = Integer.parseInt(p.substring(8)); if (s == 500) application.log("order failed", new IllegalStateException("payment gateway said no")); if (s == 301) response.setHeader("Location", "/"); response.setStatus(s); }
if (p.equals("/slow")) Thread.sleep(Long.parseLong(request.getParameter("ms")));
if (p.equals("/item/7")) throw new IllegalArgumentException("item 7 is cursed");
%>hello <%= p.length() %>
