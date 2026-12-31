create table orders(id int primary key, customer text);
insert into orders select g, 'customer ' || g from generate_series(1,1000) g;
select count(*)
  from orders
 where id > 10
   and customer like 'c%';
select * from missing;
insert into orders values (1, 'duplicate');
select 1/0;
select pg_sleep(0.3);
do $$ begin raise warning 'low stock: % left', 3; end $$;
select pg_terminate_backend(pg_backend_pid());
